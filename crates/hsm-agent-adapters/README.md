# hsm-agent-adapters

Strict, Company-agnostic ports around `hsm-agent-core`.

| Concern | Canonical interface | Concrete owner |
|---|---|---|
| Provider | `tower::Service<ProviderAttempt>` from `hsm-agent-transport` | Provider HTTP/SDK adapter above this crate |
| Tools | `Tool` / `Tools` from `hsm-agent-tools` | Governed Company OS `ToolRegistry` facade |
| Context | `CompactionGate` from `hsm-agent-context` | Company OS LCM admission gate |
| Turn execution | `TurnExecutor` from `hsm-agent-core` | Composed runtime executor |
| Memory | `MemoryAdapter` | Company OS memory/search service or local embedder |
| Persistence | `PersistenceAdapter` | Company OS journal/store or local durable store |
| Governance | `GovernanceAdapter` | Company OS policy and receipt service |
| Governed effects | `ExecutionAdapter` | Sandbox/tool/code execution service |

The facade re-exports existing canonical traits instead of creating parallel
provider, tool, context, or turn interfaces. Its own ports carry opaque
authority/session identity and typed evidence. They do not contain tenant,
Postgres, HTTP, provider SDK, concrete registry, credential, or Console types.

`PersistenceAdapter` is intentionally fail closed: a fresh effect may execute
once; a completed identical effect replays its receipt; an unfinished or
conflicting effect requires reconciliation. Governance sees the exact typed
input and its canonical SHA-256 binding. `ExecutionAdapter` receives both a
governance receipt and effect lease and must validate their issuers, scope,
action, input digest, payload binding, generation, and single-use state before
any effect.

Deterministic fakes live in `testing`. Contract tests prove bounded retrieval,
deny-by-default and argument-bound governance, forged-evidence refusal,
single-dispatch leases, payload binding, stable completed replay, and
reconciliation for ambiguous or conflicting claims.
