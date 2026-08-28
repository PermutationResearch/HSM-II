# Design: session interface handoff (chat ↔ terminal)

**Bead:** hsm-live-session-attach-8d9e (slice 3, design-first)
**Status:** proposed
**Date:** 2026-08-27

## Problem

Agent Orchestrator's most novel mechanic moves a *running* conversation between a raw PTY view and a structured chat UI without losing the provider conversation, governed by explicit `drain` vs `interrupt` policies with a durable outbox covering the controller gap. Company OS has the two endpoints of that spectrum built but disjoint: the governed worker lane (frame protocol over piped stdio — now with live attach + steer + nudges) and the attended tier (`attended_session.rs`, a real PTY for a human-watched vendor CLI). Nothing moves a session between them.

## What we should NOT copy

AO needs handoff because its two surfaces hold *different controllers* over one live process. Our governed lane already gives the console everything a chat view needs (attach = output, steer = input, receipts throughout) **without changing controllers** — the host loop stays the only controller for the run's whole life. That is a stronger invariant than AO's, and we should not trade it away for a literal port.

## Decision: converge on views, not controllers

1. **The governed lane never hands off.** "Chat view" and "terminal view" are both *renderings of the attach stream* plus the steer/nudge input paths. Slice 1+2 already deliver this; a terminal-styled rendering of the same SSE stream is a console styling exercise, not a runtime mechanic. The host loop's controller role is immutable per run.
2. **The attended tier gets attach, not the worker tier a PTY.** Wire `AttendedSession.session` (already an `hsm_session_mux::Session`) into the same output registry (`run_steer::register_output`-shaped entry at `spawn_attended`), so attended runs appear in the console's attach pane exactly like governed runs. One viewer abstraction over both tiers.
3. **Tier selection happens at dispatch, not mid-run.** A run is born attended (human terminal, PTY) or governed (frame protocol). "Move this run to my terminal" becomes: cancel-with-park or complete the current run, then re-dispatch the task on the attended tier — which the task model already supports (durable task state, nudges pending across runs, `waiting` as terminal operator handoff). The seam AO papers over with a live outbox, we already have as first-class run boundaries with receipts.
4. **Drain vs interrupt maps onto existing verbs.** AO's `drain` = let the current turn finish, then park: implement as a queued-cancel (`cancel_queued`) plus a `waiting` handoff at the turn boundary. AO's `interrupt` = cancel now: the existing cancellation capability. Both already receipt.

## Consequences

- No new protocol, no controller-transfer state machine, no outbox: the ledgered task/run model absorbs the whole problem.
- Remaining implementation work is small and listed on the bead: (a) register attended sessions in the output registry; (b) a terminal-styled console rendering of the attach stream; (c) a `park-and-redispatch-attended` operator verb composing existing cancel/queued-cancel + dispatch.
- Cost of this stance: a re-dispatch loses in-provider conversation state unless the worker's resume/session mechanism carries it (vendor CLIs with `--resume` can; the frame-protocol worker compacts). That is the honest price of keeping single-controller runs, and it is the right trade for a governed system.
