# Embeddable Agent Core — nanocodex adoption plan

Date: 2026-07-19
Upstream: https://github.com/gakonst/nanocodex (default branch `master`, **Apache-2.0**, ~20k Rust LOC, 7 crates)

## 1. What nanocodex actually is

A small, headless, **library-first** Rust agents SDK. No app server, no JSON-RPC
layer, no global runtime, no UI required. The CLI, Harbor adapter, and the
Python/Node/WASM bindings are all thin adapters over one public library API.

Crate boundaries (the part worth copying):

| Crate | LOC | Responsibility |
|---|---|---|
| `nanocodex-core` | 1,610 | Dependency-light prompts, typed events, model config, complete typed Responses wire/domain types |
| `nanocodex-service` | 3,237 | Persistent WebSocket transport, stream processing, typed errors, **Tower** service/client, retry middleware, telemetry |
| `nanocodex-tools` | 8,959 | Built-in tools, **code mode**, heterogeneous tool registry, public `Tool` trait |
| `nanocodex-mcp` | 1,198 | Background MCP transports, discovery catalog, **BM25 `tool_search`**, deferred code-mode dispatch |
| `nanocodex` | 4,465 | Owned agent lifecycle, builders, ergonomic re-exports |
| `nanocodex-macros` | 245 | `#[tool]` proc macro |
| `nanocodex-observability` | 320 | Tracing / OTLP |

### The four subsystems requested

**(a) Core event loop** — `crates/nanocodex/src/model/agent.rs` (880 LOC).
`build()` spawns a stateful agent driver and returns `(Nanocodex, AgentEvents)`.
`Nanocodex` is a *cheap, cloneable command handle*; `prompt(...)` queues a turn and
returns a `Turn` immediately, the driver proceeds independently, and
`turn.result()` awaits the typed result. Dropping the event receiver makes event
production a no-op. Session continuity uses `previous_response_id` on a healthy
socket and **transparently replays retained history after a reconnect**.

**(b) Context management** — `model/context_manager.rs` (477) + `model/compaction.rs` (467).
Token-budgeted retention: user-turn boundary detection, model-generated-item
classification, tool-output truncation, retained-message truncation on char
boundaries, and explicit token-estimate adjustments for images and encrypted
function outputs.

**(c) Code mode** — `crates/nanocodex-tools/src/code_mode/` (980 LOC + `runtime.js`).
The model writes JavaScript; it runs in a **local Node.js child process**; the cell
calls back into the **Rust tool registry** over a newline-delimited JSON protocol on
stdin/stdout (8 MiB line cap), with a cell registry, `exec`/`wait` specs, initial and
default yield timeouts, and stored values across cells.

**(d) Tool calling** — `crates/nanocodex-tools/src/runtime.rs` (920) + `nanocodex-macros`.
`#[tool(description = "...")]` turns an async Rust fn into a typed tool: derives JSON
Schema from the arguments, decodes the call, awaits, serializes the result. One
**heterogeneous registry** holds internal, custom, and MCP tools behind a public `Tool`
trait. MCP tools are *deferred*: only the compact `tool_search` definition is in the
initial prompt; matches are activated on demand and callable from the same code cell.

## 2. Company OS today — honest comparison

| Dimension | nanocodex | Company OS | Verdict |
|---|---|---|---|
| Packaging | 7 focused crates, ~20k LOC | **one `hyper-stigmergy` crate, ~354k LOC, 200+ `pub mod`** (+4 small crates) | **Adopt nanocodex** |
| Embeddability | `Nanocodex::new(key)` → `(handle, events)`; Python/Node/WASM bindings | No library-first surface; runtime entangled with Postgres, tenancy, capabilities | **Adopt** |
| Agent loop | 880 LOC driver, cheap handle, typed `Turn` | `src/personal/enhanced_agent.rs` **4,661 LOC**, DB/tenant-coupled | **Adopt shape** |
| Tool registry | 920 LOC + `#[tool]` macro derives schema | `src/tools/registry.rs` **8,110 LOC**, manual schemas | **Wrap, don't rewrite** |
| Context mgmt | Precise token budgeting, tool-output/image truncation | `src/lcm/` 3,065 LOC — governance-first: marker inventory, fail-closed admission gate, rollback pointer, receipts | **Merge both** |
| Code mode | True code mode (model writes JS → Node → Rust tools) | Only *"pi-codemode-style" batch tool dispatch* (`src/tools/batch_tools.rs`) — many tools per round-trip, **not** model-authored code | **Adopt, but governed** |
| Transport | Composable **Tower** stack, retry/reconnect | No composable service boundary | **Adopt** |
| MCP | Deferred activation + BM25 `tool_search` (small prompt) | Many MCP servers, eagerly described | **Adopt** |
| Durability | Reconnect + in-memory replay only | **Encrypted private tool-cycle journal, crash-boundary resume, provider idempotency/retrieval capability, reconciliation-required semantics** | **Company OS is ahead — keep** |
| Security | Code mode spawns raw `node` with tool access | Dedicated-UID VCS broker, Seatbelt, capability ledgers, governed executor sandbox (`services/executor/src/sandbox.ts`) | **Company OS is ahead — keep** |

### The two things we must NOT copy 1:1

1. **Raw `node` code mode.** Spawning an unsandboxed Node child that can call the
   tool registry is precisely the unconstrained-execution posture the VCS-broker
   programme spent weeks eliminating. Code mode must execute inside the existing
   governed executor sandbox (`validateSandboxUserCode`, execution-boundary,
   execution-evidence), with tool dispatch capability-checked per call.
2. **Reconnect-and-replay as the durability model.** nanocodex has no durable
   crash recovery. Company OS's tool-cycle journal + `provider_recovery`
   (`IdempotencyAndRetrieval` vs `ReconcileOnly`, no-replay of completed side
   effects) is strictly stronger and must remain authoritative.

## 3. Licensing (Apache-2.0) — non-negotiable

Vendoring or porting is permitted, but §4 requires:
- retain the upstream `LICENSE` and all copyright/attribution notices;
- ship a `NOTICE` file naming nanocodex and its copyright holder;
- **mark every modified file as changed**, with provenance headers pointing at the
  upstream path and commit SHA.

Vendor under `third_party/nanocodex/` (unmodified, pinned commit) and keep our
adaptations in first-party crates that depend on it, so provenance stays obvious.
A literal 1:1 copy with attribution stripped is not acceptable.

## 4. Plan

- **Phase 0 — Vendor + license compliance.** Pin upstream commit under
  `third_party/nanocodex/`, add `NOTICE`, provenance headers, a drift check, and a
  `cargo deny`/license gate.
- **Phase 1 — `hsm-agent-core` crate.** Extract typed events, prompt/model config,
  and the `(handle, events)` + `Turn` lifecycle out of the monolith. Cheap cloneable
  handle; dropping the receiver is a no-op. No Postgres in this crate.
- **Phase 2 — Composable transport.** Tower `Service` boundary for provider calls
  with retry/reconnect, **bound to** `provider_recovery`'s capability contract so
  recovery stays fail-closed.
- **Phase 3 — Context management merge.** Port nanocodex token budgeting
  (tool-output/image/message truncation, turn boundaries) *under* the existing LCM
  admission gate so compaction still cannot erase constraints or proof, and still
  emits receipts.
- **Phase 4 — `#[tool]` macro + registry facade.** Proc macro deriving JSON Schema
  from fn args; a heterogeneous registry facade over the existing 8,110-LOC registry.
  No rewrite of tool behaviour.
- **Phase 5 — Governed code mode.** Cell registry, exec/wait specs, line protocol
  (8 MiB cap), stored values — executing in the executor sandbox, with per-call
  capability checks and evidence. Never raw `node`.
- **Phase 6 — Deferred MCP + BM25 `tool_search`.** Shrink the initial prompt;
  activate matching tools on demand.
- **Phase 7 — Bindings.** Python/Node/WASM adapters over the same handle.
- **Phase 8 — Evals + independent review.** Parity evals vs upstream; security
  review of code mode and the transport boundary before enabling by default.
