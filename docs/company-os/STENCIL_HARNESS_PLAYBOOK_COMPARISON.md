# Stencil Harness Playbook vs Company OS

**Review date:** 2026-09-02
**Source:** [The Harness Playbook](https://stencil.so/blog/harness-playbook) by Can Bölük (2026-09-02)
**Scope:** compare the playbook's proposed agent-harness architecture with the supported Company OS path in this repository. This is a capability and architecture review, not a claim that every `src/` experiment is part of the product.

## Executive verdict

Company OS and Stencil are solving adjacent problems.

Stencil's playbook is primarily about the *inside of one agent session*: one journal-derived session authority, a trusted host/sandbox split, bounded cancellable jobs, a composable Director stack, provider/model compatibility knowledge, a small stable tool grammar, and a typed transcript/rendering protocol.

Company OS is primarily about the *operating system around many sessions*: a company-scoped operational graph, tasks and goals, DRI/human governance, spend, memory, connectors, evidence, evaluation, promotion, and recovery. It already has unusually strong ledger, tenant, admission, receipt, and promotion machinery. Its runtime-consolidation work is moving toward the playbook's boundaries, but the current product does not yet expose one materialized session DOM or one generic Director/job/component protocol across all surfaces.

The honest scorecard is therefore:

| Layer | Judgment |
| --- | --- |
| Company/task/world authority | **Company OS is stronger and live.** Postgres is the company-scoped operational authority, with replayable aggregate streams, governance, spend, memory, tasks, goals, and evidence. |
| One-session authoritative state | **Partial.** Company OS has extensive append-only ledgers and replayable run/task/workflow/fork/tool records, but transcript, context-manager state, tool-cycle state, and runtime objects are not one Stencil-style materialized session tree. |
| Host policy and governed effects | **Strong / live, with boundary work continuing.** Admission, task leases, human gates, receipts, bounded inputs, tenant binding, and a sandboxed Code Mode path exist. |
| Cancellation and bounded work | **Strong kernel slice; partial product-wide unification.** `hsm-agent-core`/`hsm-agent-runtime` provide cancellation, ordered events, terminal agreement, and bounded cleanup. Not every legacy or external job surface is the same process-shaped primitive. |
| Director/control-plane composition | **Partial.** Durable workflow frames and bounded loop/parallel plans exist, but there is no generic, session-DOM-backed Director stack that any extension can push/pop around candidate yields. |
| Provider compatibility | **Partial.** Provider-neutral transport, host-model binding, capability-gated retry/recovery, routing, and deferred compaction exist. A single taxonomy/classes/providers compatibility compiler, dialect repair layer, and semantic forced-tool policy are not evidenced as a unified live surface. |
| Tool surface | **Strong native surface; dynamic long tail partial.** Governed registry, schemas, MCP, Code Mode, and BM25 `tool_search` exist; Code Mode/tool search is explicitly a scoped pilot, and tools still carry a conventional execute/result contract rather than one universal state-stream object. |
| Interface/transcript protocol | **Partial.** Typed API/run events, Console projections, review artifacts, snapshots, and browser/eval harnesses exist. A shared typed component model and exactly-once transcript block protocol across TUI/web/remote clients do not. |
| Formal verification of the UI transcript | **Gap relative to Stencil.** Company OS has formal/replay work for several runtime and ledger contracts, but no checked `ElasticSlots`-style transcript model was found in this checkout. |
| Improvement feedback | **Strong governance analogue.** `company_papercut` records operational friction and can promote it to a governed task; trace/refiner artifacts and promotion gates exist. Online self-modifying harness updates remain review-only. |

The practical takeaway: Company OS should borrow Stencil's *session-kernel abstractions*, not replace its company ledger with a second harness-specific state system.

## What the playbook actually proposes

The article says an agentic harness has game-engine-like responsibilities: it maintains an authoritative world, journals changes, runs untrusted actions, replicates state to multiple views, schedules actors, interprets commands, adapts protocols, and renders a real-time interface. Its design envelope uses four architecture tests—multiplexed local workspace, remote driver, spectator, and autonomous “Factorio”—varying locality, interactivity, trust boundary, and concurrency. The five consequences are:

1. **One authoritative session:** rewind, fork, resume, replication, and inspection derive from the same journaled state.
2. **Trusted control plane:** host owns session state, inference, policy, routing, approval, limits, and journaling; a sandbox receives bounded execution requests.
3. **Bounded work:** tool calls, subagents, and background jobs are cancellable streams with central limits and observability.
4. **Explicit compatibility:** model/provider quirks are structured knowledge with precedence and an explicit `unknown` state.
5. **Views as projections:** TUI, web, remote client, and subagent inspector render the same state rather than becoming authorities.

Those claims are from the article's [design envelope](https://stencil.so/blog/harness-playbook#the-design-envelope), [state](https://stencil.so/blog/harness-playbook#the-state), [runtime](https://stencil.so/blog/harness-playbook#the-runtime), [control plane](https://stencil.so/blog/harness-playbook#the-control-plane), [inference](https://stencil.so/blog/harness-playbook#the-inference), [tool surface](https://stencil.so/blog/harness-playbook#the-tool-surface), and [interface](https://stencil.so/blog/harness-playbook#the-interface) chapters.

The rest of this note tests those consequences against Company OS evidence.

## Capability matrix

### 1. Authority, replay, fork, and resume

**Stencil requirement.** The session is one materialized tree/DOM. Events are property-change patches; runtime objects may cache or index the tree but are not another source of truth. Rewind is a tree diff; replication is a patch subscription; controller and actor are separate. The article calls out state that commonly escapes a message journal—todo state, retry counters, subagent registry, streaming flags, and extension closures—and says that a log is not authoritative unless state can be derived from it.

**Company OS evidence.** This repository has a serious replay architecture. The world-model contract says Postgres is the single source of operational truth for a `company_id`; task state and metadata have immutable event streams and replay/drift functions. The database-role contract lists complete snapshot streams for goals/projects, agents, memory, company configuration, run lifecycle, task-run snapshots, workflow frames, run forks and execution intents, active models, connector sessions, routines, context policy, shared-thread sessions, channel membership, and task operational state. The runtime inventory says Company OS supplies “tenant, task/run, policy, context admission, journal, recovery, tool governance, persistence, and receipts” and that harness logs/Console caches are projections rather than canonical state.

**Judgment: partial for Stencil's session claim, strong for Company OS's company claim.** Company OS has more durable business aggregates than Stencil describes, but they are not one session tree. The transcript/context manager, private tool-cycle journal, runtime event stream, workflow-frame projection, and UI projections remain distinct boundaries. This is not automatically wrong—the company ledger is a wider authority—but it means a rewindable, inspectable *agent session* still needs an explicit aggregate/read model that folds all session-relevant state.

**Evidence:** [world-model-and-intelligence.md](./world-model-and-intelligence.md) (world-model and replay boundary); [DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md](./DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md) (immutable streams/replay caches); [AUTHORITATIVE_RUNTIME_INVENTORY.md](./AUTHORITATIVE_RUNTIME_INVENTORY.md) (supported path and store authority); `migrations/20260809180000__tool_execution_event_sourcing.sql` (tool execution events/replay/drift).

### 2. Trusted host, sandbox, subagents, and workspaces

**Stencil requirement.** The host retains policy, session state, inference, tool routing, approval, limits, and journaling. The sandbox is an obedient, bandwidth-bounded execution stub. The same boundary applies to subagents: isolated copy-on-write workspace views return diffs rather than sharing mutable authority. Cancellation must cross a kill boundary that can actually terminate work; cooperative signals alone are insufficient.

**Company OS evidence.** This is one of Company OS's strongest areas. The supported path routes through Company OS admission and the governed `ToolRegistry`/executor. Code Mode refuses to open unless the executor attests an enforced sandbox; its nested-call policy is deny-by-default, and dispatch receipts are durable. The VCS broker provides governed copy-on-write workspace clones with platform backends and extensive filesystem/security regressions. Thread-scoped workspaces, Apple Container, Docker/executor isolation, path/symlink checks, bounded output, process timeout/kill behavior, and tenant/task/run capability binding are present across the action layer.

The extracted kernel also matches the playbook's lifecycle shape: `hsm-agent-core` exposes a retained cancellation capability and bounded executor cleanup drain; `hsm-agent-runtime` owns ordered observation, cancellation-to-terminal draining, exactly one driver-owned terminal, and agreement between terminal events and typed results. The provider executor requires a durable tool journal when provider tools are registered, caps prompt/model calls, and drives a deferred-compaction lane at turn boundaries.

**Judgment: strong live foundation; partial unification.** Company OS meets the host-policy and governed-effect intent more directly than a typical chat loop. The remaining gap is a single process/job primitive for every shell, subagent, remote function, daemon, and long-running tool, with one inspect/message/kill surface. Current code has several bounded executors and lanes, but the runtime inventory itself records duplicate lifecycle, provider, tool, context, and code-execution paths awaiting convergence.

**Evidence:** `src/company_os/code_mode_session.rs` (enforced sandbox, deny-by-default nested policy, compact prompt, deferred MCP); `crates/hsm-agent-core/src/agent.rs` (cancellation and bounded cleanup); `crates/hsm-agent-runtime/src/lib.rs` (ordered events/terminal agreement); `crates/hsm-agent-transport/src/executor.rs` (durable tool journal, limits, compaction); `src/company_os/vcs_broker/workspace_clone.rs` and `src/company_os/vcs_broker/` tests (CoW isolation); [HSMII_ACTION_LAYER.md](../HSMII_ACTION_LAYER.md).

### 3. Tool execution as a structured state stream

**Stencil requirement.** A tool call is one stateful object that moves from argument streaming to running to settled. Input, output, diagnostics, usage, cancellation, model result, human rendering, and journal record are views of that object. Output is bounded once at the primitive boundary and background work uses one cancellable job protocol.

**Company OS evidence.** Company OS has durable tool execution events, `ToolDefinition`/typed tool registries, input/result digests, governed admission and refusal receipts, structured run events, output spill/preview handling, truncation receipts, and typed terminal outcomes. Tool execution can be replayed and projection drift can be detected. The native runtime also emits model-call, tool-call, tool-result, compaction, and lifecycle events.

**Judgment: partial.** The evidence is substantially more structured than “return a string,” and the durability/governance story is stronger. However, the public tool seam is still conventionally an async `execute` returning `ToolOutput`; the state-stream object is assembled across executor, journal, event, and UI layers rather than being the one authoritative tool element proposed by Stencil. Diagnostics, previews, human presentation, and model-facing output are not yet one universally shared typed lifecycle contract.

**Evidence:** `migrations/20260809180000__tool_execution_event_sourcing.sql`; `crates/hsm-agent-tools/`; `src/tools/registry.rs`; `src/company_os/agent_hooks.rs`; `src/company_os/execution_controller.rs`; [STRICT_RUNTIME_ADAPTERS.md](./STRICT_RUNTIME_ADAPTERS.md).

### 4. Control plane: settings, inheritance, and multi-turn behavior

**Stencil requirement.** Settings are declared typed variables with scope, persistence, inheritance, replication, and policy flags. A generic Director stack owns candidate-yield decisions across turns: `Pass`, `Continue`, `Yield`, `Push`, `Done`, and `Fail`. Plan, goal, reminders, forced tools, and verification all compose through that same primitive and are journaled.

**Company OS evidence.** Company OS has typed guardrail/effective-policy contracts, task/run policy and context admission, human-required gates, DRI ownership, workflow definitions, workflow frames, sequential/parallel/loop decisions, approvals, waits, workflow contracts, and runtime policy delta artifacts. Workflow frames are durable and replayable; the workflow authoring docs explicitly define bounded nodes and restart/recovery behavior. The system also has task-local reversible harness overlays and capability references.

**Judgment: partial and split by domain.** Company OS can express and govern multi-step workflows, but it does not currently expose a generic Director interface that arbitrary extensions can use to own a candidate yield in the same session loop. Workflow frames are server-authored orchestration objects, not a stack of in-band session behaviors. Configuration is distributed across company, agent, task, runtime-policy, and environment contracts rather than declared as one replicated convar-like namespace with automatic child inheritance. This is a high-value runtime-consolidation target, not a reason to add another parallel workflow ledger.

**Evidence:** `src/company_os/workflow_frames.rs`; `src/company_os/workflow_frame_operations.rs`; `src/company_os/workflow_contract.rs`; [workflow-authoring.md](./workflow-authoring.md); [effective guardrail/runtime policy modules](../../src/company_os/effective_guardrails.rs) and `src/company_os/runtime_policy_activation.rs`.

### 5. Provider/model compatibility and corrective inference

**Stencil requirement.** Compatibility facts live in a taxonomy/classes/providers knowledge base with explicit precedence and `unknown`, rather than provider-name branches. Semantic requests such as forced tool calls are translated by inference: soft prompt first, native flag only when safe, bounded retries, then escalation. Tool schemas are model-facing dialects that may be repaired when unambiguous. Strict sampling has provider-specific dialects and shared budgets. The provider layer also owns malformed-JSON/tool-call repair, repetition detection, token counting, discovery, search, and compaction scheduling.

**Company OS evidence.** Company OS has provider-neutral `ProviderAttempt`/`ChatResponse` contracts, a provider router with explicit reversion and concurrency permits, immutable `HostModelBinding` (provider/model/source/attestation/fallback), capability-gated retry/recovery, spend/turn quotas, and honest `reconcile_only` classifications for OpenRouter/Ollama. The transport owns context budgeting and a deferred-compaction state machine that plans before the hard threshold, observes subsequent turns, validates trajectory misses, repairs once, and installs through a gate. Local Ollama models are supported and measured; the meta-harness and eval packs record model/runtime evidence.

**Judgment: strong policy and identity, partial compatibility knowledge.** The binding/recovery design is a notable Company OS strength: it refuses ambient model substitution and refuses unsafe automatic retry across an ambiguous provider boundary. The repository does not show one compiled taxonomy/classes/providers registry covering all model quirks, a general semantic forced-tool implementation, provider-specific strict-schema budgets/dialects, or a universal malformed-output repair layer. Some provider adapters and tool validators do these things locally; the inventory explicitly acknowledges duplicate provider paths awaiting convergence.

**Evidence:** `src/company_os/host_model_binding.rs`; `src/company_os/model_gateway.rs`; `crates/hsm-agent-transport/src/route.rs`; `crates/hsm-agent-transport/src/attempt.rs`; [PROVIDER_RECOVERY_CONTRACTS.md](./PROVIDER_RECOVERY_CONTRACTS.md); `crates/hsm-agent-context/src/deferred.rs`; [COMPANY_OS_AGENT_CHAT_LAUNCH.md](./COMPANY_OS_AGENT_CHAT_LAUNCH.md).

### 6. Tool roster, discovery, deep primitives, and feedback

**Stencil requirement.** Permanent schemas tax every model call, so keep a tiny stable roster and put the long tail behind a stable `dyn`/code surface. Version tools and carry an intent field. Prefer semantically deep primitives such as one resource-materialization `Read` and a policy-aware `Bash`. Give agents an AutoQA path to report confusing or broken tools.

**Company OS evidence.** Native Company OS has a broad governed registry (files, shell, git, browser, HTTP/data, memory, tasks, connectors, governance, and more), explicit schemas, Company tool discovery/describe routes, MCP bridges, and Code Mode. `hsm-agent-tools` implements BM25 deferred `tool_search`; only searched tools become active, active definitions are bounded, and MCP handshakes are dormant until an admitted search. Code Mode begins with a compact `exec`/`wait`/`tool_search` surface. This is a good architectural match to Stencil's stable-surface idea.

The limitation is product status and depth. The Code Mode/tool-search path is explicitly a scoped measurement pilot, not the general worker backend. The native roster remains large in ordinary worker paths, and resource access is spread across read/list/document/browser/archive tools rather than one universal resource URL/materializer. Tool schemas are versioned in several contracts, but a universal `name + version + intent + input + output + diagnostics + usage` protocol was not found. `company_papercut` is a strong AutoQA analogue: an agent can record a dead end, broken tool, flaky command, or recurring friction with run/task/tool links; Company OS deduplicates occurrences, exposes history, and can promote the issue into one governed task. It is operationally stronger than a local text file, but it is not yet an automatic online repair loop.

**Evidence:** `crates/hsm-agent-tools/src/tool_search.rs`; `src/company_os/code_mode_session.rs`; `src/tools/registry.rs`; [COMPANY_OS_MCP_SERVER.md](./COMPANY_OS_MCP_SERVER.md); `src/tools/company_papercut.rs`; `src/company_os/papercuts.rs`; [HSMII_ACTION_LAYER.md](../HSMII_ACTION_LAYER.md).

### 7. Views, rendering, transcript, and verification

**Stencil requirement.** Tool authors emit semantic typed components; renderers own layout, themes, icons, colors, pacing, truncation, and external-input sanitization. The transcript has a formal block lifecycle (`active → finalized → committed`) with mutable versus append-only blocks, exactly-once history, resize policy, and a TLA+ model. Verification is a non-destructive, off-screen, multi-instance protocol that defines UI success rather than a test helper.

**Company OS evidence.** Company OS has typed API/run events, server-authoritative workflow/run stories, trust-trail projections, review artifacts, snapshot capture, artifact/blob storage, Console routes, and a browser harness contract. The quality-cockpit design makes “show me why” a product rule: scores link to run stories, evidence, actions, costs, and promotion gates. The extracted runtime has invariant/projection diagnostics, and many ledger contracts have replay/drift/checkpoint tests.

**Judgment: partial, with a clear UX opportunity.** Company OS does preserve truth across projections better than a chat-only application, but there is no common typed component tree shared by Console, terminal/TUI, remote inspector, and subagent views. There is no single transcript block protocol with Stencil's mutable/append-only commit semantics, nor a checked terminal-resize model in the current checkout. Browser verification is documented and partly implemented, but the system map still calls the browser harness partial. Company OS should apply the playbook's “views are projections” rule to its run story, live stream, review, and terminal surfaces without adding a second truth store.

**Evidence:** [agent-quality-observability-product.md](./agent-quality-observability-product.md); [TASK_OS_SYSTEM_MAP.md](./TASK_OS_SYSTEM_MAP.md) (run stories, snapshots, browser harness, status labels); `crates/hsm-agent-runtime/src/diagnostics.rs`; `src/company_os/run_execution_events.rs`; `src/company_os/trace_store.rs`; `web/company-console/`.

### 8. Language/runtime stack and extension ergonomics

**Stencil requirement.** Use a systems language to make the architecture harder to violate; keep extensions in an embedded Python runtime with a `@remote` boundary so sandboxing and `Eval` are dependable. The article is explicitly opinionated that TypeScript's many equally normal styles make generated extensions harder to maintain, while Rust provides useful constraints.

**Company OS evidence.** Company OS already has a Rust kernel, provider-neutral crates, typed tool ABI, Rust Company OS core, TypeScript Console/executor, and Python eval/meta-harness/refiner scripts. Runtime-consolidation contracts prohibit the minimal kernel from importing Postgres, providers, registries, tenancy, or product state. The executor has an enforced sandbox lane and Code Mode; Python is available to eval/refiner workflows.

**Judgment: aligned at the core, not equivalent at the extension layer.** Rust is a natural fit and the extracted dependency direction is a meaningful advantage. Python is not currently the embedded, inspectable, remote extension runtime described by Stencil; Python mostly belongs to offline/eval tooling, while production extensions are Rust, TypeScript/MCP, or executor code. The repository also still carries explicitly classified legacy/adapter paths, so the architecture is a consolidation program rather than a fully unified stack.

**Evidence:** [AUTHORITATIVE_RUNTIME_INVENTORY.md](./AUTHORITATIVE_RUNTIME_INVENTORY.md); [STRICT_RUNTIME_ADAPTERS.md](./STRICT_RUNTIME_ADAPTERS.md); [EMBEDDABLE_AGENT_CORE_ADOPTION.md](./EMBEDDABLE_AGENT_CORE_ADOPTION.md); `services/executor/`; `scripts/meta-harness/`.

## Where Company OS is clearly ahead

The Stencil article does not attempt to be a company operating system. Company OS supplies capabilities that should not be inferred from a session harness:

- **Tenant-scoped operational truth:** company, task, goal, project, agent, DRI, memory, spend, connector, run, artifact, and governance rows bound by `company_id`.
- **Human accountability at the edge:** `requires_human`, DRI assignment, approval/inbox, governance events, refusal receipts, verifier evidence, and break-glass/reconciliation paths.
- **Business continuity:** context recovery, task/run re-entry, task checkout, SLA/priority state, follow-up tasks, and durable task metadata/lineage.
- **Evidence and promotion:** eval packs, deterministic KPI verifiers, run stories, trace/refiner artifacts, before/after promotion gates, rollback scaffolding, and a quality-cockpit model.
- **Governed external effects:** capability refs, connector accounts/sessions/triggers, MCP ingestion, effect claims, idempotency, append-only receipts, and a VCS/CoW broker that protects workspace publication.
- **Operational feedback:** `company_papercut` turns recurring agent/tool friction into deduplicated evidence and then a governed task, preserving the signal in the company graph.

These are not minor additions to an omp-style chat loop; they change the unit of reliability from “did this turn render?” to “can this company trust, recover, explain, and improve this work?”

## Highest-leverage gaps to close

### P0 — Make the session a first-class replayable aggregate

Define a provider-neutral session projection that folds the transcript, context-budget/compaction state, tool-call lifecycle, active capabilities, Director/workflow state, subagent handles, and terminal/result state from one ordered journal. Keep Postgres task/run/company aggregates as the business authority, but give every client a stable session snapshot + patch stream. A session fork/rewind should be an explicit successor/branch operation over that projection, not an inference assembled from several caches.

### P0 — One bounded job and cancellation contract

Converge shell commands, tool calls, subagents, remote functions, daemons, and provider calls on one inspectable job object with bounded input/output, spill locators, timeout, cancellation/kill, status, and terminal receipt. Route every legacy lane through the extracted runtime or classify it as adapter/research. This is where the playbook's “cancellation must kill something” becomes a measurable Company OS invariant.

### P1 — Add a generic Director/continuation port

Introduce a product-neutral Director contract above `hsm-agent-core` and below Company OS workflow adapters. It should own candidate-yield decisions, bounded retries/forced capabilities, push/pop lifecycle, and replayable state. Existing workflow frames, plan/goal/reminder behavior, human approval, and verification should adapt to it rather than create separate loop semantics.

### P1 — Centralize model capability knowledge

Create a versioned provider/model capability registry with explicit precedence and `unknown`, covering tool choice, reasoning, strict schemas/grammar dialects, streaming, token counting, compaction, search, multimodal endpoints, retries, and output repair. Make semantic requests (for example “must call this tool”) resolve through that registry and emit the selected fallback/escalation evidence. Keep `HostModelBinding` as the authority identity; this proposal adds compatibility knowledge, not another model selector.

### P1 — Stabilize the tool protocol and long tail

Give every tool a canonical version and intent, with one structured lifecycle for input, preview, execution, result, diagnostics, usage, truncation, and receipts. Promote the compact `exec`/`wait`/`tool_search` idea only after the pilot has worker-path evidence. Add a resource URI/materialization layer where it reduces tool duplication; retain specialized Company OS governance tools where their domain semantics matter.

### P2 — Shared projections and formal UI invariants

Define a small semantic component/event vocabulary for Console live streams, run stories, terminal adapters, review views, and remote inspectors. Add an off-screen multi-instance verification surface and formally specify the exact-once/resize/streaming rules that matter for the terminal adapter. The quality cockpit's “show me why” path should consume these projections rather than reparse ad hoc strings.

### P2 — Close the consolidation gate before claiming parity

The runtime inventory contract was run in this checkout on 2026-09-02 and failed because `hsm_inbox_ingest.rs` and `hsm_workspace_clone_bench.rs` are missing from the catalog. `shared-tree-doctor --attribute` reported 0 fatal issues and 2 warnings for untracked migrations (`20260901070000__company_skill_versions.sql` and `20260902010000__ccir_registry.sql`). This does not invalidate the architecture, but it means “one canonical runtime” is not a green claim for this checkout. Fix the inventory/catalog drift and keep the duplicate-path ledger current before promoting any Stencil-inspired runtime boundary as complete.

## Recommended adoption sequence

1. **Instrument first:** choose one canonical Company OS agent-chat session and emit a session snapshot/patch stream that joins existing run, tool-cycle, compaction, capability, and workflow evidence without changing authority.
2. **Unify lifecycle next:** adapt the extracted `hsm-agent-runtime` and `hsm-agent-transport` contracts to the Company OS worker and Code Mode paths; make bounded jobs and terminal receipts observable through the same session projection.
3. **Add Directors and compatibility:** implement the generic continuation port and provider capability registry behind focused contract tests; migrate one plan/verification workflow and one forced-tool case.
4. **Harden the views:** make Console/live stream/run story/terminal projections consume the same typed state and add non-destructive multi-instance verification.
5. **Only then expand the long tail:** move deferred MCP/tool search from pilot to measured worker use, add resource materialization where useful, and retire duplicate provider/tool loops.

## Verification performed for this review

- Retrieved the article's Markdown source and checked its section structure and excerpts, including the design envelope, state, runtime, control plane, inference, tool surface, interface, stack, and appendices.
- Inspected the canonical Company OS docs and implementation surfaces cited above.
- Ran `node scripts/shared-tree-doctor.mjs --attribute`: **passed with 0 fatal issues and 2 warnings** (untracked migrations listed above).
- Ran `node scripts/runtime-inventory-contract.mjs`: **failed** with `Cargo binaries missing from catalog: hsm_inbox_ingest.rs, hsm_workspace_clone_bench.rs`.
- Recorded the failed inventory gate in the required operational papercut log. No product code was changed for this comparison.

## Source and repository index

- Stencil: [The Harness Playbook](https://stencil.so/blog/harness-playbook), especially [design envelope](https://stencil.so/blog/harness-playbook#the-design-envelope), [state](https://stencil.so/blog/harness-playbook#the-state), [runtime](https://stencil.so/blog/harness-playbook#the-runtime), [control plane](https://stencil.so/blog/harness-playbook#the-control-plane), [inference](https://stencil.so/blog/harness-playbook#the-inference), [tool surface](https://stencil.so/blog/harness-playbook#the-tool-surface), and [interface](https://stencil.so/blog/harness-playbook#the-interface).
- [world-model-and-intelligence.md](./world-model-and-intelligence.md)
- [intelligence-layer-dri-alignment.md](./intelligence-layer-dri-alignment.md)
- [AUTHORITATIVE_RUNTIME_INVENTORY.md](./AUTHORITATIVE_RUNTIME_INVENTORY.md)
- [TASK_OS_SYSTEM_MAP.md](./TASK_OS_SYSTEM_MAP.md)
- [HSMII_ACTION_LAYER.md](../HSMII_ACTION_LAYER.md)
- [STRICT_RUNTIME_ADAPTERS.md](./STRICT_RUNTIME_ADAPTERS.md)
- [PROVIDER_RECOVERY_CONTRACTS.md](./PROVIDER_RECOVERY_CONTRACTS.md)
- [agent-quality-observability-product.md](./agent-quality-observability-product.md)
- [EVAL_AND_META_HARNESS.md](../EVAL_AND_META_HARNESS.md)

## Implementation follow-up

The P0/P1 session-kernel slice described above is now implemented in
crates/hsm-agent-runtime/src/session_kernel/ and exposed to Company OS
through src/company_os/session_kernel.rs. The slice deliberately keeps the
Company OS ledger authoritative: the runtime aggregate folds an ordered
journal, while the Company OS adapter only binds company/task/run identity and
returns the shared typed projection. Focused runtime tests cover replay,
rewind/fork, terminal refusal, bounded cancellation/kill, continuation replay,
capability precedence, structured receipts, projection atomicity, and
transcript invariants. Product-wide migration of every legacy executor onto
the seam remains a follow-up; this does not change the earlier partial/strong
judgments for existing Company OS surfaces.
