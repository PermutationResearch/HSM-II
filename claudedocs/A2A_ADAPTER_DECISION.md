# Decision record: retire the a2a_adapter sidecar

**Bead:** hsm-a2a-adapter-decision-o8vq
**Status:** executed — sidecar, `/rpc` route, bin target `src/bin/hsm_a2a_adapter.rs`, and `documentation/references/a2a_schemas/` removed (retired 2026-09-28 on the src-review branch; deletions landed on main 2026-10-04); `A2A_MESSAGE_CONTRACTS.md` retained as historical reference.
**Date:** 2026-08-27 (decided); 2026-09-28 (retired)

## What it is

The retired `src/bin/hsm_a2a_adapter.rs` was an 803-line standalone JSON-RPC 2.0 sidecar implementing a homegrown "A2A Minimal v1" protocol — NOT the Linux Foundation/Google Agent2Agent spec. It farmed tasks to the external `hermes` CLI and kept state as flat files under `.hsmii/a2a_adapter/`.

## Why retire

- **No production callers.** Not mounted in any router, no feature flag, `test = false` bin target, no test suite. The only consumer is `hsm_transcript_indexer.rs`, which reads its *cold filesystem output* — a reader of historical files, not a runtime dependency.
- **Everything it does now has a governed equivalent.** Delegation → `subagent_delegation.rs` (capability grants, spawn trees, receipts). Messaging → `agent_channel` (durable, attested, receipted, redacted). Its filesystem state sits outside every ledger, redaction, and receipt invariant the platform enforces.
- **It compounds the Hermes/execute-worker/executor naming confusion** (three overlapping execution terms already documented as a hazard) and its protocol would need a from-scratch governance retrofit to be trustworthy.

## Decision

1. The sidecar binary, unauthenticated `/rpc` endpoint, and schemas are removed. The multi-agent demo no longer starts the sidecar.
2. `A2A_MESSAGE_CONTRACTS.md` remains as a historical reference, and `hsm-transcript-indexer` continues reading existing output files.
3. **If external interop with the *public* A2A spec ever matters,** that is a new bead with a real spec target, built on the governed substrate — not a revival of this sidecar.
