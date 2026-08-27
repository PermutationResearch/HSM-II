# Design: governed agent-originated guidance for live runs

**Bead:** hsm-agent-steer-governance-utg0 (design deliverable)
**Status:** proposed
**Date:** 2026-08-27

## Problem

`run_steer` (src/company_os/run_steer.rs) is operator-only by authority check, immediate, and deliberately non-durable (refused when the run is not live; delivered steers are receipted as task events). Two upcoming producers want to guide live runs and cannot: the SCM observer (hsm-scm-feedback-routing-7np6 — CI failed, review comments arrived) and parent runs supervising delegated children (hsm-subagent-progress-push-tbec's inverse direction). Widening `run_steer` to agents would hand model-originated text a direct stdin-injection path into another model's run — an authority expansion with a spoofing surface we deliberately do not have.

## Decision: two primitives, not one widened one

**Steer stays operator-only.** It is the interrupt authority: immediate, principal-token-authenticated, non-durable, refuse-if-not-live. No agent, system daemon, or parent run ever acquires it.

**Add `nudge`: durable, governed, cooperatively-drained guidance.**

- **Transport:** a task-scoped thread on the existing agent_channel substrate (task-thread channel type already exists) — durable in Postgres, receipted, rate-limited, sender attested at tool construction. No new message store.
- **Delivery:** the worker loop drains its task's nudge thread at safe points (turn boundaries — the same seam where steer's mpsc receiver is drained today), presenting nudges as attributed context, not as synthetic user/operator input. Workers that don't support mid-run input simply pick nudges up at next dispatch — which also defines the not-live semantics: a nudge to a non-live run is *pending*, durably, and delivered on the next run over the task. This is the piece steer intentionally refuses to be.
- **Authority (who may nudge which run):**
  1. A parent run → its own descendants (checked against the immutable `parent_run_id`/`root_run_id` lineage in the child's capability grant).
  2. An attested system principal (e.g. `scm-observer`) holding an explicit nudge capability grant, scoped per company.
  3. Nobody else. No peer-to-peer nudging (peers already have channels for conversation; nudge is specifically "guidance the run loop will inject"), no broadcast.
- **Receipts:** append a governance/task event per nudge at send time AND per delivery at drain time (send ≠ seen; both facts matter for audit, mirroring steer's true/false delivery honesty).
- **Bounds:** steer's existing payload cap (16 KB) and a per-sender rate limit; a bounded pending-queue depth per task with oldest-drop + dropped-receipt so a spammy producer cannot grow unbounded ledger state.
- **Identity invariants:** compare `signer.principal` to the actor as everywhere else; never redact identity before comparison; nudge text is data — the worker prompt frames it as untrusted advisory content from its attributed source, never as operator instruction.

## Rejected alternatives

- **Warrant-scoped `run_steer` for agents:** inherits steer's non-durability (wrong for CI events that arrive while a run is parked) and grants stdin-injection authority to model output. Two producers would immediately need the durable semantics anyway.
- **Pure polling (children/observers write, runs poll on their own):** no delivery receipts, no bounded latency, and every worker reimplements the drain.

## Consequences

- 7np6 (SCM routing) binds to nudge, not steer; its "route into live run" slice becomes "send nudge + rely on drain", identical code path live or parked.
- tbec (progress push) gets its parent→child channel for free (same thread type, opposite direction is the child's progress events).
- The worker drain point is the one new seam; it lands once in the run loop next to the steer receiver drain.
