# Strict Runtime Adapter Contract

Bead: `hsm-th1.4`

The runtime kernel owns lifecycle only. Runtime composition crosses these
narrow interfaces outside `hsm-agent-core`:

| Concern | Canonical interface | Fake / contract proof |
|---|---|---|
| Provider | `tower::Service<ProviderAttempt>` via `hsm-agent-transport` | `hsm-agent-transport/tests/stack.rs`: scripted provider, capability-gated ambiguous retry, stable idempotency key |
| Tools | `Tool` and immutable `Tools` via `hsm-agent-tools` | crate unit and macro tests: typed input, validated definitions, duplicate/name refusal |
| Context | `CompactionGate` via `hsm-agent-context` | `tests/budgeting.rs`: scripted gate, refusal without mutation, receipted admitted compaction |
| Turn execution | `TurnExecutor` via `hsm-agent-core` | kernel lifecycle fakes: success/failure, active cancellation, queued no-dispatch cancellation |
| Memory | `MemoryAdapter` via `hsm-agent-adapters` | bounded fake search, explicit truncation, authority isolation |
| Persistence | `PersistenceAdapter` via `hsm-agent-adapters` | fresh execute lease, exact completed replay, ambiguous/conflicting reconciliation |
| Governance | `GovernanceAdapter` via `hsm-agent-adapters` | deny by default; exact typed input bound to canonical SHA-256; issued receipt ledger |
| Governed effects | `ExecutionAdapter` via `hsm-agent-adapters` | refuses forged receipt/lease, payload substitution, scope/action/digest mismatch, or a consumed lease before fake execution |

## Direction

`hsm-agent-adapters` depends inward on the four existing canonical crates. The
kernel does not depend on the facade or any sibling adapter. Company OS and
local embedders implement the ports above the facade. The machine contract in
`scripts/runtime-inventory-contract.mjs` checks this dependency direction and
scans adapter source for concrete product/provider/store coupling.

## Fail-closed side effects

Before any external effect, the composition layer obtains:

1. a matching allowed `GovernanceReceipt`; and
2. an `EffectClaim::Execute` lease durably recorded by `PersistenceAdapter`.

A completed identical effect returns `Replay` with its receipt and is not
executed again. An unfinished, conflicting, stale, or mismatched claim returns
`ReconciliationRequired` or an evidence error. `ExecutionAdapter` validates
authority scope, action, canonical payload digest, issued governance receipt,
issued lease, generation, and single-use dispatch state before it performs
work. These contracts preserve the existing Company OS provider and tool-cycle
rule: ambiguous effects are never blindly replayed.

## Gate boundary

Gate 3 defines and proves strict ports. It does not migrate every Console, CLI,
eval, native-worker, or external-worker caller. That convergence and terminal
event parity belongs to Gate 4 (`hsm-th1.5`). Concrete Postgres/Company OS
implementations remain product-owned and are extracted in Gate 5
(`hsm-th1.6`).
