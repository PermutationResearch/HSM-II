# NanoCodex parity and security gate

Bead: `hsm-nanocodex-evals-review-ik2`  
Pinned upstream: `81386c9885c96c91fba235d634e391b198e660f1`  
Reference integrity: `third_party/nanocodex/MANIFEST.sha256` (87 files)

This is the closure evidence for Phase 8 of the embeddable-agent-core
adoption. “Parity” means the observable contracts selected from the pinned
upstream source, not byte-for-byte implementation identity. HSM deliberately
replaces two upstream mechanisms: raw-Node code mode is governed by the
executor sandbox, and reconnect/replay is subordinate to provider-recovery
capabilities and reconciliation.

## Reproducible gate

Run:

```bash
CARGO_INCREMENTAL=0 bash scripts/nanocodex-parity-eval.sh
```

The script first verifies the vendored hash manifest and source anchors. It
then runs the mapped Rust packages and the 98-case governed-executor suite.
The executor portion needs permission to use macOS `sandbox-exec`, loopback
sockets, and child processes; denial by an outer development sandbox is an
environment failure, not a passing result.

## Upstream-derived contract matrix

| Contract | Pinned upstream evidence | HSM proof | Required outcome |
|---|---|---|---|
| Handle/turn lifecycle | `crates/nanocodex/src/agent.rs`: queue capacity 8, prompt validation before enqueue, oneshot `Turn`, sequential driver, drop-safe result send | `hsm-agent-core`: 16 unit tests + 1 doc test | Prompt returns a typed turn; turns execute in order; dropped event/result receivers do not stop the driver; failure emits `run.error` before the single failed terminal; lifecycle events remain ordered |
| Context repair and budgeting | `crates/nanocodex/src/model/context_manager.rs`: paired call/output repair, orphan removal, capped tool text, image preservation, provider usage plus local tail | `hsm-agent-context`: 7 unit + 13 budgeting tests | Incomplete tool pairs are repaired only for the prompt; raw history is preserved; lossy reduction is receipted; token accounting includes the unsent local tail; compaction triggers at the configured threshold and trimming stops at the first non-tool boundary |
| Typed tool calling | `crates/nanocodex-tools/src/runtime.rs`: heterogeneous registry, model definitions, typed input, async execution, serialized result | `hsm-agent-tools`: 33 unit + 7 macro/registry tests | Registry names/schemas validate before exposure; valid JSON calls execute; invalid calls fail without panic; results preserve success/failure semantics |
| Surface-neutral lifecycle | Upstream driver owns one terminal result per turn | `hsm-agent-runtime`: 4 conformance tests across all registered surfaces | Every surface observes the same tool-event ordering and exactly one terminal; observer failure cancels and drains before reuse |
| Transport retry | `crates/nanocodex-service/src/middleware/retry.rs`: bounded retry service, request cloning, exponential delay | `hsm-agent-transport`: 5 unit + 15 full-stack tests; CLI 5 process tests; Company OS adapter 13 tests | Retry budget is bounded; permanent failures stop; a retry reuses the same request/key; every capability receives a mandatory durable turn cursor; registered tools require durable claim/result journaling with replay/reconciliation; Company OS and CLI persist intent, acceptance, and finish evidence |
| Governed code-mode boundary | Upstream wire/pragma/cell contracts in `crates/nanocodex-tools/src/code_mode/`; raw `NodeHost` is explicitly rejected by the adoption plan | `hsm-agent-tools` protocol tests + `services/executor` 98-case suite + monolith driver/transport tests | Wire compatibility is retained while guest code runs in a string-code-disabled VM context with hardened cross-realm bridges and no raw workspace, module, network, process/stdout, host-control, or unsandboxed opt-out authority; nested calls are capability-checked and host-receipted; terminal evidence, teardown confirmation, absolute lease, frame quotas, and cross-cell call identity fail closed |

## Deliberate stronger deviations

1. `BoundaryOutcome::Ambiguous` is not an ordinary retryable error. A
   `ReconcileOnly` route performs exactly one dispatch and returns typed
   `AgentError::ReconciliationRequired`; only an attested
   `IdempotencyAndRetrieval` route may retry, with the same key.
2. Code mode never invokes upstream's unsandboxed `NodeHost`. Source validation
   occurs before opening an evidence scope, executor control routes require a
   dedicated host bearer, and the code-mode sandbox has no workspace or network
   authority.
3. Context replacement remains behind the LCM admission gate. Refusal leaves
   history byte-for-byte untouched, and admitted compaction returns a receipt.
4. Every executor constructor requires a `DurableTurnCursor` loaded from the
   session's durable dispatch journal, regardless of recovery capability.
   Reconstructing the same session from that high-water mark allocates a
   strictly newer `{session}:{turn}` key. The headless CLI requires an explicit
   append-only journal path and proves a repeated session advances `:1` → `:2`.
5. Registered provider tools cannot be exposed without a
   `ToolExecutionJournal`. Durable admission precedes execution, completed
   results replay without re-execution, and failure to persist a post-effect
   result returns typed reconciliation rather than continuing the model loop.

## Verification result (2026-07-22)

`CARGO_INCREMENTAL=0 bash scripts/nanocodex-parity-eval.sh` passed end to end
with local macOS permissions: all 87 vendored hashes matched the pinned commit,
all source anchors matched, all mapped Rust suites passed, and the governed
executor passed 98/98. The root library check also passed. Restricted-shell
executor runs are not valid evidence because the outer sandbox denies
`sandbox-exec`, loopback listeners, and child-host startup.

The post-remediation broad run also passed transport (5 unit + 15 stack), CLI
(5 process), Company OS adapter (13), monolith code-mode driver (16), and
code-mode transport (4; the live executor E2E remained explicitly ignored
because `HSM_CODE_MODE_LIVE_E2E=1` was unset). `cargo fmt --all -- --check`,
`git diff --check`, `bash scripts/agent-red-squigglies.sh`, and
`br dep cycles` passed. The Beads drift gate reported zero critical, one
warning, and three informational differences.

## Promotion scope

Governed code mode is currently eligible for review on **macOS only**, where
the executor requires an enforced Seatbelt profile. Non-darwin creation is
intentionally refused even when the general development opt-out is set. Linux
default-on promotion remains blocked until an enforced Landlock/seccomp
launcher and equivalent adversarial tests exist. Transport/retry is portable
subject to its provider capability and durable-cursor contracts.

## Independent review

The required independent review covers the governed code-mode execution
boundary and the transport/retry boundary together. The Bead must not close and
neither boundary may be promoted default-on until that reviewer returns an
explicit approval with no unresolved blocking finding. The final verdict and
any remediations are recorded here and in the Bead ledger.

Status: **APPROVED by fresh independent review**.

Review history: the first completed defensive review returned **BLOCK** on
2026-07-22 for same-realm guest/process recovery, restart-unsafe
`ReconcileOnly` keys, unjournaled registered-tool effects, optional/incomplete
provider journaling, and a timing-dependent quota test (94/95 in that run).
Those findings were recorded as a failing Beads gate and repaired. The current
candidate uses a separate VM context with string code generation disabled and
constructor-escape regression coverage; requires durable cursors for every
transport; journals tool admission/result with replay and reconciliation;
persists provider intent/accepted/finish evidence in Company OS and the CLI;
and replaces the quota delay with a deterministic failure signal. A fresh
independent verdict is still required; these remediations do not self-approve.

The next fresh review also returned **BLOCK**. It confirmed the repairs above
but reproduced concurrent CLI processes allocating the same turn and
interleaving journal JSON, and found that code-mode teardown treated signal
delivery as confirmed child exit. Those findings are recorded as a newer
failing ledger result. The candidate remains open while process-safe journal
allocation and bounded child-close confirmation are added and re-reviewed.

The second-block repairs now hold an exclusive OS journal lock from the durable
high-water read through the full headless turn, emit each record as one
serialized append, and prove four simultaneous processes allocate distinct
turns while preserving valid JSON. Code-mode termination now awaits the child
`close` event within a fixed bound; an unconfirmed close retains the session
and active evidence. The focused CLI suite passed 6/6, the executor suite
passed 98/98, its TypeScript build passed, and the full pinned parity gate
passed again. The fresh independent rereview returned **APPROVE** after
confirming unique `:1` through `:4` concurrent turns, valid journal records,
shared bounded child-close confirmation, and retained unresolved teardown
state. Its focused evidence passed CLI 6/6, executor host/session 25/25, and
transport 5 unit + 15 stack tests, with no new blocking defect found.
