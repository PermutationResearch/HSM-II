# Embeddable Agent Core — nanocodex adoption plan and status

Plan drafted: 2026-07-19. This document version: 2026-07-22.
Upstream: <https://github.com/gakonst/nanocodex> — **`MIT OR Apache-2.0`**
(dual-licensed; the plan's first draft said "Apache-2.0" only, corrected per
`third_party/nanocodex/PROVENANCE.md`, which also records why we comply with
the stricter Apache-2.0 terms anyway). Vendored at pinned commit
`81386c9885c96c91fba235d634e391b198e660f1`; ~20k Rust LOC across 7 crates.

## 1. What nanocodex is

A small, headless, library-first Rust agents SDK: no app server, no global
runtime. The CLI and bindings are thin adapters over one public library API.
The four subsystems adopted: (a) the agent event loop (`(handle, events)` +
typed `Turn`), (b) token-budgeted context management, (c) code mode, (d) the
`#[tool]` macro + heterogeneous tool registry.

## 2. Non-negotiables (things NOT copied 1:1)

1. **Raw `node` code mode.** Upstream spawns an unsandboxed Node child with
   live tool-registry access. Code mode lands only inside the governed
   executor sandbox with per-call capability checks (Phase 5).
2. **Reconnect-and-replay durability.** Company OS's tool-cycle journal +
   `provider_recovery` (`IdempotencyAndRetrieval` vs `ReconcileOnly`,
   no-replay of completed side effects) is strictly stronger and stays
   authoritative. This became the transport's `BoundaryOutcome` capability
   gate.
3. **License hygiene.** Vendor unmodified under `third_party/nanocodex/`
   (drift-checked in CI); every derived first-party file carries a
   provenance header naming the upstream path, pinned SHA, and
   modifications; `NOTICE` lists all derived files.

## 3. Phase status

| Phase | Deliverable | Status |
|---|---|---|
| 0 | Vendor + license compliance (`third_party/nanocodex/`, `NOTICE`, `PROVENANCE.md`, `scripts/check-vendored-nanocodex.sh`, CI step) | **Done 2026-07-19** |
| 1 | `crates/hsm-agent-core`: `(Agent, AgentEvents)` lifecycle, cheap cloneable handle, typed `Turn`, ordered `EventSink` | **Done 2026-07-19** |
| 2 | `crates/hsm-agent-transport`: Tower `Retry` stack, capability-gated retry (`BoundaryOutcome` × `RecoveryCapability`), `AgentError::ReconciliationRequired`; monolith `HttpChatService` (OpenRouter/Ollama) with journal-before-dispatch (`company_os::agent_transport_adapter`) | **Done 2026-07-19/20** |
| 3 | `crates/hsm-agent-context` under the LCM admission gate (`lcm::agent_context_gate::LcmCompactionGate`); executor wired onto `ContextManager` (bead `hsm-agent-executor-context-wiring-6nc`, closed) | **Done 2026-07-20** |
| 4 | `crates/hsm-agent-tools-macros` (`#[tool]`) + `crates/hsm-agent-tools` (trait, validated registry) + `src/tools/agent_tools_facade.rs` (byte-identical schema pass-through over the existing registry) | **Done 2026-07-20** (bead `hsm-nanocodex-tool-macro-fpv`) |
| 5 | Governed code mode (executor sandbox, per-call capability checks) | **Done for macOS 2026-07-22** — bead `hsm-nanocodex-governed-code-mode-b5l`; Linux remains fail-closed until a Landlock/seccomp launcher is implemented |
| 6 | Deferred MCP activation + BM25 `tool_search` | **Done 2026-07-31** — bead `hsm-nanocodex-mcp-tool-search-ls8`. Scope was resolved by the 2026-07-25 decision: an embedder/library capability plus a flagged measurement pilot, **not** a general worker backend. `company_os::code_mode_session` composes it behind `HSM_CODE_MODE_COMPANIES` (unset = nobody; non-macOS fail-closed), and both live probes pass against a running executor — transport round-trip and the session-level executor+DB E2E that asserts the compact `exec`/`wait`/`tool_search` prompt and a persisted `code_mode_dispatch` receipt |
| 7 | Python/Node/WASM bindings over the agent handle | Partial — bead `hsm-nanocodex-bindings-e5n`. `crates/hsm-agent-bindings` holds the toolchain-free session core, a **Python (pyo3) shell tested against real CPython**, and a **Node (napi) addon tested against real Node v22** (6 smoke tests through `index.mjs`). **WASM is blocked on kernel work, not binding work** — see below |
| 8 | Parity evals + independent security review before default-on | **Done 2026-07-22** — bead `hsm-nanocodex-evals-review-ik2`; reproducible gate and matrix in `NANOCODEX_PARITY_AND_SECURITY_REVIEW.md` |

### Phase 7: why WASM is not a thin shell

Verified, not assumed. Two independent blockers sit in the kernel, so no amount
of binding-side work reaches a browser:

- `blocking::BlockingAgent` builds a `new_multi_thread` runtime and relies on
  `block_on` and `spawn_blocking`. None exist on `wasm32-unknown-unknown`.
- `agent::AgentBuilder::build` requires a live `tokio::runtime::Handle` and
  `spawn`s the driver, so even a promise-returning wrapper cannot construct a
  session there.

A WASM shell therefore needs a runtime abstraction in `hsm-agent-core` plus an
async adapter — a kernel change that should be its own bead, sequenced against
whether an in-browser embedder is actually wanted.

**Decision 2026-08-04 (bead `hsm-2cu`): won't-do, kernel stays runtime-concrete.**
The product question was answered with evidence, not scheduling pressure: no
bead, document, or roadmap entry names a consumer for a browser or edge
embedder; the Console is server-backed and embeds nothing in-page; the Node
out-of-process path (`hsm_agent` streaming-JSON + `acp::AcpAgent`) already
covers every embedding request that exists; and the 2026-07-25 Phase 6 scope
decision deliberately narrowed the embedder to a library capability rather
than widening deployment targets. Keeping `hsm-agent-core` free of a runtime
seam nobody consumes is the cheaper and safer kernel. REOPEN `hsm-2cu` only
when a consumer is named in writing — the acceptance criteria there already
specify what the seam must preserve (native path unchanged through the seam,
Python/Node suites untouched, one browser turn over the same `BindingSession`
contract, no second way to drive a turn).

Related same-day work sharing the fail-closed pattern: hashline protocol core
(`crates/hsm-hashline`, bead `hsm-io9`) + file leases
(`company_os::agent_file_leases`, bead `hsm-agent-file-leases-vnz`) +
governed edits (`company_os::workspace_hashline`) — all non-promoted pending
the `hsm-native-vcs-git-jj-m0z` security gate.

## 4. Design decisions worth remembering

- **Capability duplication over dependency inversion.** `RecoveryCapability`
  (transport) mirrors `ProviderRecoveryCapability` (monolith) and
  `GateMarkerKind` (context) mirrors `lcm::MarkerKind`, with serde names
  pinned by tests on both sides — crate deps point monolith → crates, never
  back.
- **tower 0.5 vs 0.4.** The monolith pins tower 0.4; the transport crate
  re-exports its tower 0.5 so base services implement the right `Service`
  trait (`hsm_agent_transport::tower`).
- **Single-attempt base services.** `LlmClient::chat` is never wrapped —
  its internal retry chain would nest retries and erase boundary
  classification. Retry lives in the Tower stack only.
- **Two-tier context authority.** Receipted truncation is crate-decided;
  history-replacing compaction requires an LCM admission decision, and
  refusal leaves history untouched.
