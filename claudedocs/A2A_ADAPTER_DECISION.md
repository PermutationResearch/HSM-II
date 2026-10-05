# Decision record: retire the a2a_adapter sidecar

**Bead:** hsm-a2a-adapter-decision-o8vq
**Status:** executed — 2026-10-04: bin target, `src/bin/hsm_a2a_adapter.rs`, and `documentation/references/a2a_schemas/` deleted; `A2A_MESSAGE_CONTRACTS.md` retained as historical reference.
**Date:** 2026-08-27

## What it is

`src/bin/hsm_a2a_adapter.rs` (803 lines): a standalone JSON-RPC 2.0 sidecar implementing a homegrown "A2A Minimal v1" protocol (documentation/guides/A2A_MESSAGE_CONTRACTS.md + documentation/references/a2a_schemas/) — NOT the Linux Foundation/Google Agent2Agent spec. Methods: discover_capabilities, delegate_task, status_update, handoff_artifact, close_task, heartbeat_tick. It farms tasks to the external `hermes` CLI and keeps all state as flat files under `.hsmii/a2a_adapter/`.

## Why retire

- **No production callers.** Not mounted in any router, no feature flag, `test = false` bin target, no test suite. The only consumer is `hsm_transcript_indexer.rs`, which reads its *cold filesystem output* — a reader of historical files, not a runtime dependency.
- **Everything it does now has a governed equivalent.** Delegation → `subagent_delegation.rs` (capability grants, spawn trees, receipts). Messaging → `agent_channel` (durable, attested, receipted, redacted). Its filesystem state sits outside every ledger, redaction, and receipt invariant the platform enforces.
- **It compounds the Hermes/execute-worker/executor naming confusion** (three overlapping execution terms already documented as a hazard) and its protocol would need a from-scratch governance retrofit to be trustworthy.

## Decision

1. **Now:** mark deprecated (doc header on the bin + this record). No new work binds to it. The request/reply gap it might have served is landing on agent_channel instead (hsm-agent-request-reply-gvvy).
2. **After one quiet cycle with no discovered caller:** delete the bin target and schemas; keep A2A_MESSAGE_CONTRACTS.md as a historical reference. Deletion is operator-ratified since eval-loop tooling (transcript indexer) reads its old output directory — the indexer keeps working on existing files either way.
3. **If external interop with the *public* A2A spec ever matters,** that is a new bead with a real spec target, built on the governed substrate — not a revival of this sidecar.
