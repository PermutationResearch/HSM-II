# Worker dispatch has two entry points — decision record

Status: **proposed** — needs an owner ruling. Written 2026-08-19 from evidence
gathered while building the architecture map (`/workspace/~architecture`).

## The observation

`coding_worker_runtime` — the module that runs a coding turn against a real
workspace — is reached by two independent production routes:

1. **Through the run lifecycle**: `src/company_os/run_fork_execution.rs`
   dispatches after the run-fork machinery has done its work.
2. **Directly from the HTTP surface**: `src/company_os/http_worker.rs` calls
   into it without passing through the run-lifecycle path.

(`attended_session.rs` and `vendor_cli_lane.rs` also reference the module, as
session and lane plumbing rather than independent dispatch origins.)

## Why this is not a security hole

Lane and kill-switch enforcement live **inside** the worker, not at the door:
`coding_worker_runtime.rs` itself imports `worker_lane` and
`worker_kill_switch`, so a scout lane cannot mutate and a kill switch binds
regardless of which route dispatched the turn. The double-enforcement design
noted in `crates/company-os-api/src/worker_lane.rs` (lane predicate applied at
the lane *and* in the worker's capability filter) holds on both paths.

## Why it still deserves a ruling

Any **future dispatch-time invariant** — a new admission check, a new receipt
written at dispatch, a new budget reservation — must now be added in two
places, and nothing structural fails if someone adds it in one. The
architecture map can only document the duplication; it cannot keep the two
doors behaviorally identical.

## Options

- **A. Declare it deliberate.** Add a comment at both call sites naming the
  other, and a grep-style contract test asserting the set of dispatch sites is
  exactly the sanctioned list (the same pattern as
  `company-os-mutation-auth-inventory.mjs`). Cheap; keeps both routes.
- **B. Consolidate.** Route `http_worker.rs` through the same choke point
  `run_fork_execution.rs` uses, so dispatch-time invariants have one home.
  More invasive; touches a 5,308-line handler in a hot path.

## Recommendation

Option A now — the enforcement-inside-the-worker design already carries the
safety burden, and an inventory-style gate makes the duplication visible and
bounded. Option B only if a genuinely dispatch-time (not worker-time)
invariant arrives that cannot live inside the worker.

Ruling: _pending._
