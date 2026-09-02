
# HSM-II Agent Runtime Architecture and Fitness Audit

Reference date: 2026-08-30  
Target: HSM-II / Company OS repository  
Pinned revision: `2c1570ed25e5972cf73fb674da3c7c96decec684` (`feat(company-os): add governed state-first execution lane`)  
Audit export: clean committed tree at `/private/tmp/hsm-audit.wOHC1Y`  
Intended use: decide whether to adopt, embed, wrap, fork, or compose the runtime with Claude Code, Codex CLI, Pi, and OMP for serious coding-agent work.

## 0. Executive verdict

- **Identity:** HSM-II is a Company OS orchestration and governance product that contains a real embeddable Rust agent kernel, and deliberately does not reduce to that kernel because the shipping AgentChat path still owns a large legacy personal-agent loop.
- **Fit:** **7.4/10** for embedding a governed, headless agent loop; **4.5/10** as a daily-driver coding harness. The score is supported by (1) explicit typed lifecycle and cancellation contracts (`crates/hsm-agent-core/src/agent.rs:383-453`, `crates/hsm-agent-runtime/src/lib.rs:166-207`), (2) durable tool/retry/context governance in the transport stack (`crates/hsm-agent-transport/src/executor.rs:527-920` and `crates/hsm-agent-context/src/manager.rs:346-440`), and (3) a product path that still initializes `EnhancedPersonalAgent`, an eager 60+ tool registry, heuristic routing, and prompt-driven JSON loops (`src/company_os/http_companies.rs:4394-4505`, `src/personal/enhanced_agent.rs:649-891`, `src/personal/enhanced_agent.rs:1591-1889`, `src/personal/enhanced_agent.rs:2420-3225`).
- **Primary action:** **embed** `hsm-agent-core`/`hsm-agent-runtime`/`hsm-agent-context`/`hsm-agent-transport` behind a host-owned adapter. Do not adopt the whole Company OS as a daily-driver coding harness until the legacy product loop is retired or isolated behind the canonical runtime boundary.
- **Prerequisites:** make one execution authority the default, add durable session load/resume/export semantics to the minimal runtime, and prove provider/tool/permission parity on the intended host.
- **Biggest hidden risk:** architectural duality. The clean kernel contracts coexist with a 4,833-line `EnhancedPersonalAgent` and multiple product/external loops, so “using HSM-II” can silently select materially different semantics.
- **Biggest hidden strength:** the kernel makes lifecycle, bounded context, deferred discovery, retry classification, tool journaling, spill storage, and terminal-event agreement explicit and testable without importing Company OS or Postgres (`docs/architecture/HSM_II_MINIMAL_RUNTIME.md:28-50`).
- **Evidence confidence:** **medium-high**. The pinned source and focused kernel tests are strong; peer comparisons, exact provider economics, production sandbox probes, and product-path crash/restart probes remain partly unverified.

## 1. System identity

### Classification

**SOURCE:** The repository is a deliberate mix: Rust libraries and binaries form a reusable agent runtime; `src/company_os/` is a multi-tenant orchestration/ledger product; `web/company-console/` is the operator UI; `services/executor/` provides a separate Node/TypeScript execution sandbox; and research/eval binaries sit beside the product. The authoritative inventory explicitly classifies reusable kernel crates separately from Company OS and legacy paths (`docs/company-os/AUTHORITATIVE_RUNTIME_INVENTORY.md:70-146`).

**SOURCE:** The reusable kernel is split into `hsm-agent-core` (prompt acceptance, ordered lifecycle, cancellation, typed events), `hsm-agent-runtime` (single-session executor API), `hsm-agent-context` (transcript and compaction), `hsm-agent-transport` (provider-neutral attempt/retry/tool loop), `hsm-agent-provider-http` (HTTP codecs), `hsm-agent-tools` (typed tool ABI), and `hsm-agent-cli` (stdin/stdout and ACP adapter) (`docs/architecture/HSM_II_MINIMAL_RUNTIME.md:32-43`).

### License, language, and operation surfaces

- **SOURCE:** Root and kernel crates are MIT licensed (`LICENSE:1-22`; `crates/hsm-agent-core/Cargo.toml:1-8`). Third-party provenance is recorded for the nanocodex-derived portions in crate module docs and `third_party/nanocodex/PROVENANCE.md`.
- **SOURCE:** Rust 2021 is the default workspace edition with Rust 1.84 required by the workspace (`Cargo.toml:1-7`); one adapter uses Rust 2024. The executor and console add TypeScript/Node and web frontend runtimes.
- **SOURCE:** Surfaces include a headless CLI (`crates/hsm-agent-cli/src/bin/hsm_agent.rs:23-60`), JSON event streaming (`crates/hsm-agent-cli/src/lib.rs:355-389`), an ACP protocol adapter (`crates/hsm-agent-cli/src/acp.rs:257-418`), native Rust APIs, HTTP/JSON Company OS APIs, Docker/CI scripts, and the Console UI.
- **INFERENCE:** The intended operator is an authenticated Company OS operator or CI/headless host; the intended embedder is a Rust or FFI-capable host that can supply provider, tools, policy, persistence, and event sinks.

### Boundaries and non-goals

**SOURCE:** The minimal-runtime contract forbids kernel dependencies on Company OS, Postgres, provider SDKs, MCP, Wasmtime, full SkillBank, and concrete registries; those are adapters (`docs/architecture/HSM_II_MINIMAL_RUNTIME.md:28-50`). It also specifies no application-originated filesystem, network, credentials, journal, telemetry, or full catalog work before the first accepted input (`:52-80`).

**UNVERIFIED:** A complete, externally published compatibility promise for all CLI flags, ACP methods, and versioned SDK stability is not present in the pinned tree; the smallest host contract is source-visible but broader product compatibility is still an internal contract.

## 2. Full architecture

### Layered map

```text
Operator / CI / Console / ACP host
        │
        ├─ hsm-agent-cli (stdin/stdout JSON, ACP)
        ├─ Company OS HTTP + native/external adapters
        └─ web/company-console
        │
RuntimeSession / Executor (hsm-agent-runtime)
        │  submit → observe/poll → cancel → terminal_result
Turn driver (hsm-agent-core)
        │  ordered prompt queue, lifecycle events, cancellation drain
Provider-neutral transport (hsm-agent-transport)
        │  retry/reconcile, model request, deferred tool discovery, tool loop
Model adapters (hsm-agent-provider-http, local/native/Fetch/WASI)
        │
Typed tools + policy + journals + spill store
        │
Context manager + projection + deferred compaction
        │
Host-owned persistence/governance: Company OS/Postgres, local journal, artifacts
        │
Optional extension trust/WASI, MCP, sandbox executor, traces, spend ledger
```

| Layer | Owner and key symbols | Boundary | Status |
|---|---|---|---|
| User/programmatic surfaces | `hsm_agent` CLI, ACP `session/new`/`prompt`/`cancel`, Company HTTP routes | stdin/stdout JSON, ACP JSON-RPC, HTTP | **SOURCE implemented** |
| Session/history | `RuntimeSession`, `ExecutionRequest`, `Executor`, `TranscriptItem` | `submit`, `observe`, `cancel`, `terminal_result` | **SOURCE implemented** |
| Prompt/context | `ContextManager`, `ContextConfig`, projection and deferred compactor | immutable prompt projection and compaction gate | **SOURCE implemented** |
| Provider adapters | `Model`, `ProviderAttempt`, HTTP/local/Anthropic/OpenAI-compatible codecs | provider-neutral request/response seam | **SOURCE implemented** |
| Agent loop | `hsm-agent-core::drive`, `TurnExecutor` | ordered lifecycle events and terminal agreement | **SOURCE implemented** |
| Tool runtime | `Tool`, `Tools`, `ToolPolicyDecision`, transport executor | typed definitions, policy, journal, bounded results | **SOURCE implemented** |
| Permission/execution | `ToolPermissionContext`; extension `HostPolicy`; Node `kernel-sandbox.ts` | code-level policy plus Seatbelt/Landlock-seccomp executor | **SOURCE implemented; production probe skipped** |
| Memory/persistence | Company OS Postgres stores, local journal/replay, transcript projection | product authority outside kernel | **SOURCE implemented; restart semantics vary** |
| Extensions/MCP/skills | `extension_trust`, `extension_host`, `mcp_host`, lazy `skills` | signed/trusted lifecycle; dormant MCP; lazy bodies | **SOURCE implemented** |
| Observability/cost | runtime events, prompt receipts, traces, spend ledger | typed events, receipts, trace rows, spend events | **SOURCE implemented** |

### One traced request

```text
HTTP AgentChat request
  → authenticate tenant/principal and admit run
  → load/create thread history and build prompt/context
  → construct EnhancedPersonalAgent (current shipping path)
  → create prompt receipt
  → native_runtime_adapter::run_native_worker_turn
  → RuntimeSession / core driver lifecycle
  → provider attempt and retry classification
  → policy check → durable tool journal → tool execution
  → bounded/spilled result → continuation model call
  → terminal event and typed result
  → settle prompt/run receipt and persist assistant reply
```

**SOURCE:** The Company AgentChat route performs admission/history/context, initializes `EnhancedPersonalAgent`, creates a receipt, invokes `run_native_worker_turn`, settles the run, and inserts the assistant reply (`src/company_os/http_companies.rs:4067-4440`, `:4470-4552`). The adapter maps legacy completion events into typed lifecycle and wraps execution in `RuntimeSession` (`src/company_os/native_runtime_adapter.rs:109-195`, `:347-439`).

### Behavior and state

- **Termination:** core emits `run_completed` or `run_failed` as the terminal event; failure emits `run_error` then `run_failed` (`crates/hsm-agent-core/src/agent.rs:434-451`). Runtime rejects terminal/result disagreement (`crates/hsm-agent-runtime/src/lib.rs:209-230`).
- **Retry:** transport distinguishes retryable, idempotency-capable, reconcile-only, and permanent failures; ambiguous failures become reconciliation requirements. Tool loops refuse repeated/oscillating no-progress calls (`crates/hsm-agent-transport/src/retry.rs`, `src/tool_loop.rs`).
- **Cancellation:** queued turns are not polled after cancellation; active turns receive a bounded drain window before a typed cancelled result (`crates/hsm-agent-core/src/agent.rs:404-428`).
- **Streaming/backpressure:** events are ordered through `EventSink`; payload construction is lazy and receiver-drop safe (`crates/hsm-agent-core/src/events.rs`, tests in `crates/hsm-agent-core/src/agent.rs`). Provider streaming normalization is handled in transport; exact external backpressure under a slow consumer is **UNVERIFIED**.
- **Parallel tools/subagents:** the minimal core executes one ordered turn at a time. Multiple tool calls can be represented by the transport/provider contract, but a parallel executor and isolated subagent scheduler are not part of the minimal `RuntimeSession` API. Company OS has separate worker/delegation machinery; equivalence to isolated child sessions is **UNVERIFIED**.
- **Graceful exit/crash/`kill -9`:** tool/provider journals and Company OS receipts are designed to make partial effects and reconciliation explicit. The minimal runtime itself is in-memory; `RuntimeSession` has no `load_session`/resume API. ACP advertises `loadSession: false` (`crates/hsm-agent-cli/src/acp.rs:257-299`). Exact file-edit survival across `kill -9` is **UNVERIFIED**.
- **Rewind/fork:** Company OS run-frame tools provide governed rewind/fork/replay previews; these are product control-plane features, not a primitive on the minimal Rust session interface. Product semantics are source-visible; a full arbitrary-session branch export is **UNVERIFIED**.

### Sources of truth and coupling

| Concern | Canonical source | Replaceability |
|---|---|---|
| Messages/events | kernel transcript + typed event stream; Company OS mirrors receipts | Replaceable event sink; product persistence adapter required |
| Tool effects | governed ToolRegistry/transport journal and executor receipts | Tool implementation replaceable behind `Tool`; effect authority is host-owned |
| Artifacts | spill store / Company OS blob-artifact lane | Replaceable if locator and receipt contracts remain |
| Configuration | typed constructors plus env/config at host edges | Replaceable, but product path still has env/global configuration |
| Permissions | typed `ToolPolicyDecision`, `HostPolicy`, tenant/run capability | Replaceable policy source only by narrowing, not bypassing authority |
| Provider | `Model`/`ProviderAttempt` service | Strong swap boundary; semantic parity on reasoning items remains partial |
| Product loop | `EnhancedPersonalAgent` and legacy registries | Weak boundary; requires migration rather than substitution |

## 3. How it is coded

### Production-software assessment

- **Language/runtime — 8/10 (high confidence):** Rust gives a small, typed, importable core with explicit async boundaries; the CLI can accept input before Tokio/provider/journal initialization (`crates/hsm-agent-cli/src/bin/hsm_agent.rs:84-192`). Node/TypeScript sandboxing and the Company OS monolith add packaging and process-boundary cost.
- **Modularity — 8/10 for kernel, 4/10 for product path (high confidence):** kernel crates separate loop, context, tools, transport, providers, and CLI. The shipping path still wraps `EnhancedPersonalAgent`, a 4,833-line god object with eager world/memory/tool initialization and prompt routing (`src/personal/enhanced_agent.rs:521-604`, `:649-891`).
- **Observability — 8/10 (medium-high confidence):** typed lifecycle events, prompt receipts, trace rows, refusal receipts, and spend events exist. Event payload detail can be compact or full (`crates/hsm-agent-transport/src/executor.rs:155-185`, `:239-243`); product trace listing filters settlement-pending rows and enforces company ownership (`src/company_os/traces.rs:43-155`).
- **Robustness — 8/10 kernel / 6/10 product (medium-high confidence):** durable tool journaling, spill locators, retry ceilings, loop guards, policy receipts, and compaction gates are unusually explicit. Dual-path routing and compatibility adapters remain failure modes.
- **Hackability — 7/10 kernel / 5/10 product (medium confidence):** `Tool`, `Model`, `Executor`, event sink, and context seams are clear. Product modifications still require navigating broad shared state, keyword routing, and multiple registries.

### Type, protocol, and error discipline

**SOURCE:** Tools use typed definitions and build-time empty/duplicate/name-mismatch validation (`crates/hsm-agent-tools/src/lib.rs:263-373`); constitutional model-visible tool ceiling is 40 (`:39-40`). Tool policy is versioned and deny/prompt/allow typed (`crates/hsm-agent-tools/src/tool_policy.rs:10-50`). Runtime errors distinguish not accepted, busy, missing terminal, not terminal, and terminal mismatch (`crates/hsm-agent-runtime/src/lib.rs:209-230`).

**SOURCE:** Extension manifests are canonicalized and hashed, signatures are verified against admitted Ed25519 signers, trust status has explicit transitions, generation epochs fence stale invocations, and global/company/extension/version/run kill switches veto calls (`src/company_os/extension_trust.rs:1-8`, `:96-151`). Host capabilities are deny-by-default, quota-limited, typed, and response-capped (`src/company_os/extension_host.rs:1-18`, `:52-180`).

**SOURCE:** Executor sandbox profiles are fail-closed by default: macOS Seatbelt or Linux Landlock+seccomp; no PATH fallback for the launcher; attestations record mechanism/profile/enforcement (`services/executor/src/kernel-sandbox.ts:1-17`, `:92-113`, `:168-207`). This is strong source evidence but not a live escape probe in this audit.

### Atomicity, recovery, and smells

- **Good:** tool results require a durable journal before execution; oversized outputs are spilled; continuation is built only after journal/result persistence; ambiguous provider failures are not silently retried (`crates/hsm-agent-transport/src/executor.rs:527-920`).
- **Good:** compaction is plan → gate → apply and preserves recent turns/contextual markers; refusal leaves history untouched (`crates/hsm-agent-context/src/manager.rs:346-440`, context tests).
- **Smell:** the legacy loop parses model-emitted JSON, applies keyword/command routing, and performs up to ten provider turns in a large mutable object (`src/personal/enhanced_agent.rs:1591-1889`, `:2420-3225`).
- **Smell:** history in the legacy path trims to 40 entries rather than using the semantic context manager (`src/personal/enhanced_agent.rs:1924-1933`).
- **Gap:** transcript model has no reasoning-item accounting (`crates/hsm-agent-context/src/manager.rs:19-24`), so provider-specific hidden reasoning usage is not yet a first-class budget dimension.

### Verification distribution

**PROBE:** On the clean export at the pinned revision, `RUST_MIN_STACK=8388608 bash scripts/cargo-reliable.sh test -p hsm-agent-core -p hsm-agent-runtime -p hsm-agent-context -p hsm-agent-tools -p hsm-agent-transport` completed successfully. The run included context budgeting/projection suites, core lifecycle tests, typed tool-policy tests, transport replay/retry/tool-loop tests, and transport stack tests; final output reported zero failures. This validates the kernel contracts, not the full Company OS route, provider credentials, or sandbox escape boundary.

**MEASURED:** A source attribute scan counted 27 core, 14 runtime, 35 context, 74 tools, 52 transport, 33 CLI, 22 provider-http, and 14 adapter test attributes. These are test-attribute counts, not a claim that every test was independently classified by quality.

## 4. Embeddability and minimal core

### Direct answers

- **Import/run without CLI/TUI:** **Yes.** `hsm-agent-core` and `hsm-agent-runtime` expose library traits and structs; CLI is an adapter, not the loop owner (`crates/hsm-agent-runtime/src/lib.rs:166-207`; `docs/architecture/HSM_II_MINIMAL_RUNTIME.md:32-43`).
- **Headless/RPC/ACP/event stream:** stdin/stdout JSON, ACP `session/new`/`prompt`/`cancel`, and typed event streams exist. ACP session loading is advertised false (`crates/hsm-agent-cli/src/acp.rs:257-418`).
- **Smallest useful package:** `hsm-agent-core` alone for a host-supplied `TurnExecutor`; practical provider-backed embedding uses `hsm-agent-runtime`, `hsm-agent-context`, `hsm-agent-transport`, and a provider adapter. The host calls roughly: `AgentBuilder::new`, `AgentBuilder::executor`, `AgentBuilder::events`, `Agent::prompt`, `Turn::cancel`, `EventStream::next`, `RuntimeSession::submit`, `RuntimeSession::observe`, `RuntimeSession::cancel`, `RuntimeSession::terminal_result`, `ProviderTurnExecutor::new`, `ProviderTurnExecutor::system_prompt`, `ToolsBuilder::tool`, and `ContextConfig::minimal`.
- **Host-supplied components:** tools, model service, context config, event sink, policy closure, durable turn cursor, tool journal, spill store, and product persistence are host-controlled. Permission/artifact/session stores are host adapters rather than kernel-owned defaults.
- **Unattended/concurrent operation:** headless CI is supported; a single `RuntimeSession` is intentionally single-active-execution. Multiple instances require separate host state/journals and are therefore possible, but cross-instance isolation is a host responsibility.

### A. Shipping product

```text
Console/CLI/external adapter
   → Company admission + tenant capability + Postgres receipts
   → AgentChat route
   → EnhancedPersonalAgent (legacy stateful loop)
   → native_runtime_adapter
   → RuntimeSession/core lifecycle wrapper
   → provider/tool registry/executor adapters
   → settlement + thread reply + trace/spend evidence
```

### B. Minimal kernel

```text
Host owns: Model service, Tools, Policy, Journal, SpillStore, SessionStore
                 │
          ProviderTurnExecutor
                 │
          RuntimeSession / Executor
                 │
          hsm-agent-core driver + ordered events
                 │
          host event sink + terminal result
```

Public API sketch:

```rust
let executor = ProviderTurnExecutor::new(model_service, recovery, cursor)
    .system_prompt(prompt)
    .context_config(ContextConfig::minimal())
    .tools(tools)
    .tool_policy(policy)
    .tool_journal(journal)
    .spill_store(spill);
let mut session = RuntimeSession::new(executor, event_sink)?;
let id = session.submit("inspect the repository") .await?;
while let ExecutionObservation::Event(event) = session.observe(id).await? {
    sink(event);
}
let terminal = session.terminal_result(id).await?;
```

Required modules: core driver, runtime session, provider service, transcript/context, typed tools, and a host-owned persistence/journal contract. Optional modules: HTTP codecs, MCP, skills, code mode, WASI extension runtime, Company OS receipts, sandbox executor, traces, and spend ledger.

Connections:

- **Claude Code:** invoke the kernel as a subprocess or MCP/ACP-adjacent service for plan/act or review; pass `CLAUDE.md`/workspace facts through an explicit prompt or artifact contract.
- **Codex CLI:** use the kernel as a long-running headless worker behind Codex’s sandboxed parent; return typed events and artifacts over subprocess JSON.
- **Pi:** expose it as an extension/provider/tool that keeps Pi’s narrow default tools and delegates governed turns only when selected.
- **OMP:** place it below OMP as a provider/tool execution lane, preserving OMP’s UI/edit/debug surface while HSM owns receipts and budgets.
- **Custom orchestrator:** import the Rust crates directly and supply model, tools, policy, journal, event sink, and artifact store.

**Extraction cost:** low for the kernel crates (already separated), high for the product path. First three refactors are (1) route all AgentChat turns through `ProviderTurnExecutor` rather than `EnhancedPersonalAgent`, (2) move legacy registry calls behind the typed `Tool`/policy/journal seam, and (3) add a durable session projection/load API before removing compatibility loops.

### Overhead measurement

**MEASURED:** Empty `ToolsBuilder::build()` has zero model-visible tools and therefore zero tool-schema bytes in the default ABI-only configuration. With deferred discovery, the initial visible schema is one `tool_search` definition. Serializing the exact source implementation with zero configured sources is 683 UTF-8 bytes; with the native source descriptor it is 718 bytes. These are JSON bytes, not tokenizer tokens.

**UNVERIFIED:** Exact rendered system-prompt bytes/tokens, combined provider envelope overhead, and product-path schema tax were not measured because no fixed provider/model/tokenizer/configuration fixture was available and the audit did not use production credentials. The historical minimal-runtime document reports a 3,853,664-byte arm64 binary, approximately 6.4 MiB RSS, one thread, and 4.268 ms p95 (`docs/architecture/HSM_II_MINIMAL_RUNTIME.md:218-233`); that is a committed historical measurement, not reproduced here.

## 5. Complementarity with Claude Code, Codex, OMP, and Pi

Peer baselines used for this audit: Claude Code public documentation accessed 2026-08-30 (proprietary implementation; source unavailable), OpenAI Codex CLI public documentation accessed 2026-08-30 and its public repository at that date, Pi public repository/release line `v0.83.0` where documented, and OMP public package/repository line `18.0.5` where documented. Exact peer commit resolution was not available in the isolated export; implementation claims beyond public contracts are **UNVERIFIED**.

| Axis | HSM-II | Claude Code | Codex CLI | Pi | OMP |
|---|---|---|---|---|---|
| Core size / prompt tax | **SOURCE/MEASURED:** empty ABI has 0 tools; `tool_search` 683–718 bytes; product path much larger | **DOC:** project instructions, skills, hooks, MCP; exact tax **UNVERIFIED** | **DOC:** AGENTS.md and sandboxed coding workflow; exact tax **UNVERIFIED** | **SOURCE/DOC baseline:** deliberately small TypeScript core and narrow defaults; exact frozen bytes **UNVERIFIED** | **SOURCE/DOC baseline:** Pi-derived broader harness; exact frozen bytes **UNVERIFIED** |
| Tool philosophy/count | **SOURCE:** typed registry, max 40, lazy discovery | **DOC:** built-in coding tools plus MCP; exact count **UNVERIFIED** | **DOC:** coding tools under sandbox/approval policy; exact count **UNVERIFIED** | **SOURCE/DOC:** narrow default tool set, extensions add tools | **SOURCE/DOC:** broader tool/integration surface |
| Edit/skew handling | **SOURCE:** typed tools and hashline/product brokers; full formatter/rebase semantics **UNVERIFIED** | **UNVERIFIED** internally | **DOC:** sandboxed edits; exact skew algorithm **UNVERIFIED** | **SOURCE/DOC:** Pi edit tools/extensions; exact skew behavior **UNVERIFIED** | **SOURCE/DOC:** code intelligence/edit tooling where baseline confirms; exact behavior **UNVERIFIED** |
| Session model | **SOURCE:** linear in-memory `RuntimeSession`; product has receipts/frames; ACP load false | **DOC:** sessions/resume behavior public; internals **UNVERIFIED** | **DOC:** CLI sessions and headless operation; exact tree/rewind **UNVERIFIED** | **SOURCE/DOC:** tree-shaped sessions | **SOURCE/DOC:** Pi-derived tree sessions |
| Permissions/sandbox | **SOURCE:** typed policy + Seatbelt/Landlock-seccomp executor; live escape probe skipped | **DOC:** operator permission model; OS enforcement details **UNVERIFIED** | **DOC:** OS/container sandbox and approvals are first-party claims | **SOURCE/DOC:** host/extension permissions; OS boundary **UNVERIFIED** | **SOURCE/DOC:** broader host/plugin controls; exact OS boundary **UNVERIFIED** |
| Provider portability/switching | **SOURCE:** provider-neutral `Model`; mid-session semantic parity partial | **UNVERIFIED** | **DOC:** supported model/provider configuration; switching details **UNVERIFIED** | **SOURCE/DOC:** provider adapters; switching semantics **UNVERIFIED** | **SOURCE/DOC:** provider routing is a stated surface; exact continuity **UNVERIFIED** |
| Subagents/isolation | **SOURCE:** product delegation exists; minimal session has no child API | **DOC:** subagents available; isolation internals **UNVERIFIED** | **DOC:** autonomous/headless runs; exact child isolation **UNVERIFIED** | **SOURCE/DOC:** extensions/programmatic sessions; exact child model **UNVERIFIED** | **SOURCE/DOC:** broader orchestration; exact isolation **UNVERIFIED** |
| Skills/hooks/plugins/MCP | **SOURCE:** lazy skills, dormant MCP, signed extensions | **DOC:** skills/hooks/plugins/MCP | **DOC:** MCP and AGENTS.md integration | **SOURCE/DOC:** extensions and skills | **SOURCE/DOC:** extensions/integrations broader than Pi |
| Headless/CI | **SOURCE:** stdin/stdout JSON, ACP | **DOC:** CLI/headless modes | **DOC:** headless/sandbox operation | **SOURCE/DOC:** programmatic CLI | **SOURCE/DOC:** programmatic/CLI |
| Import/RPC/ACP/SDK | **SOURCE:** Rust import + ACP adapter; no stable language-neutral SDK claim | **UNVERIFIED** implementation | **DOC:** CLI and protocol surfaces | **SOURCE/DOC:** TypeScript import/programmatic | **SOURCE/DOC:** TypeScript/package surfaces |
| Debugger/LSP/IDE | **SOURCE:** not kernel-owned; product has Console/evals | **DOC:** coding IDE/operator integration; exact internals **UNVERIFIED** | **DOC:** editor/CLI integration; exact LSP **UNVERIFIED** | **SOURCE/DOC:** intentionally smaller; exact LSP **UNVERIFIED** | **SOURCE/DOC:** code-intelligence surfaces are a differentiator where pinned package includes them |
| Context/compaction | **SOURCE:** semantic gate, projection, deferred compaction | **DOC:** context management documented, implementation **UNVERIFIED** | **DOC:** context-aware coding flow, implementation **UNVERIFIED** | **SOURCE/DOC:** session tree/context behavior | **SOURCE/DOC:** broader compaction/provider controls |
| Cost/latency | **SOURCE:** spend ledger and runtime budgets; historical kernel latency only | **UNVERIFIED** | **DOC:** usage/approval surfaces; exact accounting **UNVERIFIED** | **SOURCE/DOC:** usage hooks; exact accounting **UNVERIFIED** | **SOURCE/DOC:** provider/cost routing; exact accounting **UNVERIFIED** |
| Ownership/maintainability | **SOURCE:** MIT, source-available, but dual path | **DOC:** vendor-owned proprietary runtime | **SOURCE/DOC:** OpenAI-owned open-source CLI | **SOURCE:** small open-source core | **SOURCE/DOC:** open-source Pi-derived harness, broader maintenance surface |

### Pairing recipes and mesh risks

- **Under Pi:** package the kernel as a Pi extension/provider. Pi remains the interactive shell and narrow tool surface; HSM receives a selected task plus explicit cwd/state and returns a typed event/artifact stream. Avoid copying both full transcripts into both prompts.
- **Beside Claude Code:** use Claude Code for interactive plan/review and HSM for governed execution or durable background work. Exchange `CLAUDE.md`, artifacts, and a compact handoff manifest rather than raw transcript duplication. Permission ambiguity is the main risk: a Claude approval does not automatically authorize a Company OS capability token.
- **Beside Codex:** let Codex own OS sandbox and adversarial repository execution; run HSM as a child worker with isolated cwd and a typed result contract. Ensure cancellation kills the complete child process tree and reconcile HSM receipts after parent interruption.
- **Inside/above OMP:** use HSM below OMP as a provider/tool lane or above it as the governance/orchestration plane. Do not let OMP and HSM both own retries, context compaction, or tool authorization for the same turn.
- **As orchestrator:** HSM is strongest as the ledger/governance plane coordinating specialized harnesses; it should own task/run identity, budgets, receipts, and artifact lineage while peers own UX/edit/debug affordances.
- **When composition hurts:** two session stores, duplicated system prompts, two permission prompts, shared-worktree edits without leases, and mismatched cancellation semantics can cost more than the extra capability saves.

Real handoffs available in the source tree are `AGENTS.md`/environment context, ACP, MCP, subprocess JSON, shared worktree, event streams, artifact locators, and Company OS run/receipt contracts. Transcript ownership, capability identity, and recovery must be bound explicitly in every handoff; the current minimal ACP does not load a previous session.

## 6. Fitness for current agent-runtime practice

Scores use 0–5: 0 absent/hostile, 3 adequate, 5 reference-grade.

| Need | Score | Evidence and confidence |
|---|---:|---|
| 1. Harness-over-model honesty/overhead | 4 | **SOURCE/MEASURED:** explicit minimal-vs-product contract and schema measurement; exact full prompt/token fixture **UNVERIFIED**. Medium-high. |
| 2. Progressive context/compaction | 4 | **SOURCE:** gated semantic compaction, projection, receipts, recent-turn floor; no reasoning-item accounting. High. |
| 3. Branch/rewind/resume/export/replay | 2 | **SOURCE:** product frame previews/replay exist; minimal ACP says `loadSession: false`; general session export/rewind is not one kernel contract. High. |
| 4. Validated/bounded/skew-resistant tools | 5 | **SOURCE/PROBE:** typed build validation, 40-tool ceiling, policy decisions, journal, spill, loop guard; focused tests pass. High. |
| 5. Verification loops | 4 | **PROBE:** focused kernel suite passes; broad product E2E and real provider/browser/debugger loops not run. Medium-high. |
| 6. Enforceable permissions | 4 | **SOURCE:** typed policy, tool firewall, tenant capability and extension host policy; host integration breadth varies. High. |
| 7. OS/container sandbox | 4 | **SOURCE:** Seatbelt/Landlock-seccomp launcher and attestations; no live escape probe. Medium. |
| 8. Multi-agent without collapse | 3 | **SOURCE:** Company OS delegation/worker machinery; minimal kernel lacks child-session primitive and independent proof is incomplete. Medium. |
| 9. Provider portability | 4 | **SOURCE:** provider-neutral model and HTTP/local/Fetch/WASI adapters; provider-specific reasoning/usage parity partial. High. |
| 10. Embeddable/headless | 5 | **SOURCE/PROBE:** importable Rust crates, CLI/ACP, no-TTY core tests pass. High. |
| 11. Per-turn/tool cost/latency | 4 | **SOURCE:** budgets, spend ledger, prompt receipts; exact provider pricing/tokenizer fixture not run. Medium-high. |
| 12. Traces/eval hooks | 4 | **SOURCE:** typed events, traces, receipts, replay and eval harnesses; product-wide schema conformance still evolving. Medium-high. |
| 13. Extension security/supply chain | 4 | **SOURCE:** signatures, canonical hashes, trust epochs, kill switches, quotas; update provenance/rollback probe not run. Medium-high. |
| 14. Durable state across days | 3 | **SOURCE:** Company OS Postgres authority and journals; minimal runtime in-memory and ACP resume absent. High. |
| 15. AGENTS/ACP/MCP/worktrees | 4 | **SOURCE:** ACP/MCP/skills and repo context exist; exact inter-harness worktree protocol is host policy. Medium-high. |
| 16. Cheap/local/mid-tier models | 4 | **SOURCE:** local OpenAI-compatible adapter, bounded minimal profile, retry/loop ceilings; quality degradation behavior needs model matrix. Medium. |
| 17. CI determinism | 4 | **SOURCE/PROBE:** replay fixtures, idempotency keys, typed events, focused tests; network/provider nondeterminism remains external. High. |
| 18. Human steering | 4 | **SOURCE:** cancellation, policy/HITL, frame previews, steer/control routes; end-to-end operator UX not probed. Medium-high. |

Best current pattern: a governed, headless, provider-neutral execution kernel with durable product-side evidence.  
Legacy pattern still carried: eager monolithic personal-agent orchestration with prompt/keyword routing and duplicated registries.  
First 30 days for a serious team: canonicalize AgentChat onto the kernel, add durable session load/resume/export, publish a provider/tool/prompt fixture benchmark, and run sandbox/cancellation/crash recovery probes.

## 7. Adversarial architecture review

The steelman is that HSM-II already has the hard production properties many harnesses hand-wave: explicit terminal semantics, refusal receipts, bounded outputs, context gates, capability fencing, and a kernel that can run without the product. The review below tests that claim against scenarios; none of the listed risks is presented as an observed production failure unless marked **OBSERVED**.

### Seven repository failure scenarios

| Trigger | Consequence | Existing control | Evidence / mitigation |
|---|---|---|---|
| Legacy AgentChat route selects `EnhancedPersonalAgent` instead of transport kernel | Different tool, context, retry, and prompt semantics | Runtime adapter and inventory contract | **OBSERVED architecture:** route source cited above. Add route-level conformance test asserting kernel path. |
| Formatter/rebase changes file after hashline/read receipt | Write refusal or stale edit; worst case bypass if a caller skips seam | Fresh digest checks in governed registry/Code Mode/hashline lanes | **SOURCE control;** add adversarial rebase/format test per write API. |
| Provider disconnect after effectful tool call | Duplicate effect or lost result | Durable journal, idempotency/reconcile-only retry | **PROBE:** transport tests pass; run live disconnect against a fake provider and inspect receipt sequence. |
| Context compaction erases a constraint | Model violates task despite syntactically valid summary | Plan/gate/apply, markers, recent-turn floor | **PROBE:** context suites pass; add property tests for security/acceptance criteria retention. |
| Shared-worktree concurrent agents write same path | Lost edits or unreviewed overwrite | leases/read receipts/generated-file policy in governed product lanes | **UNVERIFIED** for every external harness; require lease contract at mesh boundary. |
| Extension manifest/signing key or update channel compromised | Trusted extension gains host capability | canonical hash, Ed25519 signer, epochs, kill switches, quotas | **SOURCE:** strong admission controls; update provenance/rollback drill remains needed. |
| Parent cancels child while subprocess/tool is still alive | Orphan process and late side effect | bounded cancellation drain; executor process-tree control | **SOURCE:** core drain; **UNVERIFIED** full process-tree kill under every adapter. |

### Five token-waste mechanisms and measurements

1. Legacy system prompt plus eager 60+ tool definitions: capture provider request JSON and count UTF-8 bytes/tokens before and after deferred discovery.
2. Re-sending full transcript every turn: compare transcript bytes and provider input tokens across turns; measure marginal growth.
3. Duplicate parent/child transcripts in a mesh: record each subprocess payload and sum repeated message hashes.
4. Oversized tool output before spill: inject 1 MiB/10 MiB results and compare recorded, sent, and spilled bytes; verify receipt-only continuation.
5. Retry/reconciliation replay: count repeated provider input tokens by idempotency key and distinguish safe replay from ambiguous duplicate attempts.

### Five workspace-corruption scenarios

- Generated file written through an ungoverned legacy registry; prevent by routing all writes through read-digest and generated-file policy checks.
- Tool runs with cwd inherited from a parent harness; prevent with explicit per-run cwd and path canonicalization.
- Two harnesses share a worktree without leases; prevent with a single edit owner or lease broker.
- Sandbox profile allows a symlink escape; prevent with realpath validation plus OS sandbox escape tests.
- Crash between file mutation and receipt commit; prevent with atomic temp/rename where possible and a reconciliation record that cannot claim success without evidence.

### Three extension/MCP compromise paths

1. Malicious manifest with a trusted signer label but invalid signature — signature verification must reject; source proves label alone is insufficient (`extension_trust.rs:103-151`).
2. Trusted extension requests an ungranted capability or exhausts quota — host policy denies by default and caps responses (`extension_host.rs:52-180`).
3. MCP server returns prompt-injection/tool metadata that causes an unbounded call — MCP is dormant/lazy, search activates schemas, and typed tool policy/journal still gates execution; add hostile metadata fixtures.

### Scaling cliffs

- Context cliff: legacy full-history trim and eager prompt assembly scale poorly with long sessions; semantic compaction helps kernel path but does not remove product duality.
- Repository cliff: broad world/memory scans and 60+ eager tools make cold start and prompt tax grow with repository/integration count.
- Parallel-agent cliff: Company OS can coordinate many runs, but each run’s provider/tool/journal/database contention and shared-worktree lease pressure need capacity measurements.

### Model tiers

- **Cheap/fast:** use minimal limits, deferred discovery, compact events, strict loop ceilings, and replayable prompts; expect lower tool-selection reliability and more refusal/repair events.
- **Local/mid-tier:** local HTTP adapter and bounded schemas are viable; keep explicit tool descriptions short and require stronger validation because JSON/tool-call compliance may degrade.
- **Expensive/strong:** larger context and model-call budgets can use richer tools, but do not disable policy, journaling, or loop guards; spend and latency evidence must remain attached to the run.

## 8. Decisive source questions

1. **Exact default tools/schemas:** empty ABI-only registry presents zero tools; deferred non-empty mode presents `tool_search` plus activated definitions. **SOURCE/MEASURED.**
2. **Prompt/schema bytes/tokens:** `tool_search` JSON is 683 bytes with no source and 718 bytes with the native source descriptor; full rendered system prompt and token count are **UNVERIFIED**.
3. **Tool disabling:** typed registry definitions are generated from registered tools, so disabling removes their definitions; product prompt instructions are **UNVERIFIED** because legacy prompt assembly can still mention capabilities.
4. **Compaction replaceability/state:** `ContextManager` accepts `ContextConfig`, `CompactionGate`, and `SummaryProvider`; it preserves recent turns and gated contextual facts, and refuses unsafe application. **SOURCE.**
5. **Session shape:** minimal runtime is linear/single-session and ACP load is false; Company OS adds event/frame replay/fork previews. Tree-shaped universal export/resume is **UNVERIFIED**.
6. **Edit skew:** governed hashline/read-digest lanes refuse stale writes; a complete formatter/rebase/concurrent-edit contract across every tool is **UNVERIFIED**.
7. **Permission location:** code-level typed policy and capability checks plus OS Seatbelt/Landlock-seccomp in executor; prompt-only permission is not the canonical kernel path. **SOURCE.**
8. **No-TTY start/stream/input/cancel/artifacts:** CLI JSON/ACP and runtime event APIs support start/stream/cancel; artifact harvest is host/product-specific. **SOURCE;** full no-TTY artifact probe skipped.
9. **Isolated child harness:** subprocess/adapter patterns exist, but a single universal typed child-spawn contract is **UNVERIFIED**.
10. **Skill loading:** descriptors are lazy and bodies load on demand (`hsm-agent-tools/src/skills.rs:1-99`). **SOURCE.**
11. **MCP:** optional, dormant host/protocol modules; discovery is lazy behind `tool_search`; execution authority remains separate. **SOURCE.**
12. **Shell/network/repo writes:** governed ToolRegistry/executor and OS sandbox own canonical effect paths; legacy bypass surfaces remain migration risk. **SOURCE/INFERENCE.**
13. **Secret redaction:** receipts and trace projections are bounded/redacted by product contracts; complete end-to-end secret redaction across every provider/tool transcript is **UNVERIFIED**.
14. **Trace schema:** runtime events, prompt receipts, trace rows, and replay schemas are versioned/typed in source. **SOURCE.**
15. **`kill -9` during tool/edit:** durable journals and receipts provide reconciliation hooks; exact post-crash artifact state is **UNVERIFIED**.
16. **Provider switching:** `Model`/attempt seam preserves typed calls and retry capabilities; reasoning-item/usage semantics across providers are **UNVERIFIED**.
17. **Executable vs prompt policy:** typed policy/host capability decisions are executable; legacy command/keyword routing and system-prompt instructions remain in product loop. **SOURCE.**
18. **UI removed:** kernel crates compile/run as libraries; Company OS routes require product state and Postgres. **SOURCE/PROBE.**
19. **Loop tests:** core lifecycle, runtime conformance, context budgeting/projection, tool policy, replay/retry/tool-loop, and transport stack tests exercise transitions; full product route transition coverage is **UNVERIFIED**.
20. **Relative to Pi:** HSM adds durable governance, receipts, deferred MCP/tool policy, Rust embedding, and product ledger; Pi remains smaller and more interactive. **SOURCE/DOC;** exact frozen overhead **UNVERIFIED**.
21. **Relative to Claude Code:** HSM lacks a mature proprietary operator UX and its integrated permission/IDE workflow; exact internal parity is **UNVERIFIED**.
22. **Relative to Codex:** HSM has source-visible kernel sandbox code, but equivalence to Codex’s hosted OS/container policy is **UNVERIFIED**.
23. **Relative to OMP:** HSM improves governance/receipts and provider-neutral embedding; OMP may still dominate edit/debug/code-intelligence UX. Comparative outcome data is **UNVERIFIED**.
24. **Multi-agent model:** Company OS has child/delegation paths; minimal kernel is one session and does not itself define isolated child context. **SOURCE.**
25. **Local models:** local OpenAI-compatible HTTP path exists; semantic/tool-call parity on mid-tier local models is **UNVERIFIED**.
26. **If frozen today:** maintain `hsm-agent-core` + `hsm-agent-runtime` + `hsm-agent-context` + `hsm-agent-transport` + selected provider/tools adapters; quarantine or retire legacy loops. **JUDGMENT.**

## 9. Reproduction plan

The following is a safe independent 90-minute plan. It assumes a clean export, no production credentials, an isolated temporary home, and a fake/local provider where a provider is required.

| Minutes | Experiment | Expected output | Cleanup / stop condition |
|---:|---|---|---|
| 0–10 | Read-only freeze: verify commit, OS/arch, Cargo/Node versions, config/env, enabled features | Reproducibility manifest; no network or credentials | Stop if revision differs from `2c1570e…` or checkout is dirty |
| 10–25 | Read kernel entrypoints and package graph listed in Sections 1–4 | Ownership/boundary map | No state change |
| 25–40 | Run focused kernel tests with `RUST_MIN_STACK=8388608 bash scripts/cargo-reliable.sh test -p hsm-agent-core -p hsm-agent-runtime -p hsm-agent-context -p hsm-agent-tools -p hsm-agent-transport` | Pass/fail by crate and suite | Stop on compile/test failure; preserve output |
| 40–50 | Run a tiny local/fake provider through `hsm_agent` with empty tools, then with one deferred tool | Capture provider JSON, event stream, tool/schema bytes, first-event latency | Stop if any credential or non-loopback endpoint is requested |
| 50–62 | Failure/recovery: fake provider disconnect after a journaled tool result; replay same idempotency key | Reconciliation event, no duplicate tool effect, terminal outcome | Stop if the fake tool effect is not isolated or a real external side effect is reachable |
| 62–72 | Cancellation: hanging fake provider/tool, cancel via runtime/ACP | `run_failed`/cancelled terminal, bounded child cleanup | Stop if process tree cannot be proven owned |
| 72–82 | Embed experiment: host imports runtime, supplies model/tool/policy/event sink, runs two isolated sessions | Two independent session IDs/journals and typed terminal results | Stop if shared cwd/state cannot be isolated |
| 82–90 | Complementarity: invoke kernel as subprocess from Pi/OMP-like host or ACP peer with explicit cwd/artifact manifest | Typed handoff, cancellation, artifact locator, no duplicate transcript | Stop on ambiguous permission identity or unbounded shared worktree |

Record: source revision, fixture, prompt bytes/tokens, schema bytes/tokens, tools presented/called, policy decisions, files/processes/endpoints touched, first useful edit latency, total latency, provider usage/cost, cancellation result, and resume integrity. Static substitutes are acceptable for unavailable proprietary peers; mark them **UNVERIFIED** rather than inferring internals.

## 10. Decision memo

- **Daily driver:** **No, conditional.** Use Claude Code/Codex/Pi/OMP for interactive coding UX until HSM’s AgentChat route no longer depends on the legacy monolith and its prompt-driven JSON loop.
- **Embeddable kernel:** **Yes.** The Rust kernel is the recommended HSM-II asset for embedding, subject to durable session load/resume/export and provider-fixture acceptance gates.
- **Mesh role:** **Yes, conditional.** Make HSM the governance/orchestration plane: task/run identity, budgets, receipts, capability policy, artifact lineage, and durable settlement. Let peers own interactive edit/debug UX and OS-specific sandbox UX.
- **Fork/extend/wrap/avoid:** **Embed and wrap the kernel; do not fork the whole product.** Keep compatibility adapters only behind an inventory/migration gate.

### Thirty-day build and risk-retirement list

1. **Canonical path:** route AgentChat and native worker turns through `ProviderTurnExecutor` with a conformance test proving one lifecycle/tool/policy/journal authority.
2. **Session durability:** add versioned load/resume/export for transcript, tool cursor, receipts, and artifacts; define crash/`kill -9` recovery tests.
3. **Fixture benchmark:** publish prompt/schema byte and token measurements for empty, deferred, and full tool configurations across one local and one hosted provider.
4. **Sandbox proof:** run Seatbelt and Landlock-seccomp escape, symlink, network, process-tree, and attestation tests in CI.
5. **Mesh contract:** define one typed subprocess/ACP handoff manifest for cwd, principal, capability scope, cancellation, artifact store, and transcript ownership.
6. **Legacy retirement:** migrate the 60+ tool registry and keyword/JSON routing behind typed tools, then mark superseded loops migration-only.

### Adoption gates

- **Runtime owner:** one route-level test shows all supported AgentChat/native/external lanes enter the same runtime and emit the same terminal/event grammar.
- **Recovery owner:** crash/replay suite proves no duplicate effect after ambiguous provider failure and preserves journal/receipt continuity.
- **Security owner:** sandbox CI proves denied network/path/process behaviors and extension trust/kill-switch transitions.
- **Performance owner:** fixture report records prompt/schema bytes/tokens, first useful edit latency, p95 latency, and per-turn/tool cost for agreed model/provider configurations.
- **Operator owner:** ACP/headless host can start, stream, steer, cancel, and harvest artifacts without TTY or implicit ambient credentials.

### Kill criteria

- Two supported product lanes continue to execute materially different loops after the canonical-path deadline.
- A crash/ambiguous provider test can produce an unaccounted or duplicated external effect.
- Sandbox escape or process-tree cleanup fails under the supported deployment platform.
- Session resume/export cannot preserve tool-call IDs, receipts, artifacts, and policy identity.
- Measured prompt/latency/cost tax exceeds the chosen peer without a corresponding governance or reliability benefit.

### Remaining claims that could reverse the recommendation

Exact full prompt/token tax, production sandbox escape resistance, universal secret redaction, complete crash-safe file-edit semantics, provider reasoning/usage continuity, isolated child-session semantics, and parity of the shipping AgentChat route with the minimal kernel remain **UNVERIFIED** or only source-inferred. Any one of those can lower the embed score; none currently outweighs the source-backed value of the kernel itself.

**Smallest true sentence:** HSM-II is for governed, durable, headless agent execution and orchestration; it should not yet be asked to be the team’s sole interactive coding harness.
