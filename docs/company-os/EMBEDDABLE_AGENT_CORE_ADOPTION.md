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
| 6 | Deferred MCP activation + BM25 `tool_search` | Open — bead `hsm-nanocodex-mcp-tool-search-ls8` |
| 7 | Python/Node/WASM bindings over the agent handle | Open — bead `hsm-nanocodex-bindings-e5n` |
| 8 | Parity evals + independent security review before default-on | **In progress 2026-07-22** — bead `hsm-nanocodex-evals-review-ik2`; reproducible gate and matrix in `NANOCODEX_PARITY_AND_SECURITY_REVIEW.md` |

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
