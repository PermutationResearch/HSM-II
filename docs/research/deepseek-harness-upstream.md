# DeepSeek Harness upstream research

Date: 2026-08-13  
Upstream: `deepseek-ai/deepseek-harness`  
Inspected commit: [`47f943859bef60e4160492346772ded9b24f765a`](https://github.com/deepseek-ai/deepseek-harness/commit/47f943859bef60e4160492346772ded9b24f765a)  
License: MIT  
Status: developer preview; upstream explicitly warns that compatibility-breaking changes are expected.

## Executive finding

DeepSeek Harness is not mainly an evaluation harness. It is a composable agent runtime and product shell built on Cordis. Its distinguishing feature is that the model adapter, session log, agent loop, tools, prompts, sandbox, persistence, UI, subagents, and diagnostics all enter through one plugin/context/lifecycle system. HSM-II already has stronger governed execution, tenancy, receipts, effect settlement, rollouts, workflow policy, and eval/promotion machinery. What HSM-II lacks is DeepSeek Harness's uniformity and inspectability inside the runtime.

The best adoption strategy is therefore selective: borrow composition manifests, capability-seam documentation, effect-scoped registration, replay fixtures, package-owned runtime invariants, and tool-result spill semantics. Do not replace HSM-II's canonical runtime or Company OS authority with Cordis, and do not import the developer-preview package graph wholesale.

## What upstream has

### 1. One plugin lifecycle for essentially every subsystem

Upstream states that there is no privileged product core to patch: plugins contribute services, typed events, and reversible effects to a shared context, and registrations unwind when their owning plugin unloads. The model adapter, tool registry, session log, and agent loop are all replaceable through the same composition mechanism. This is materially more uniform than HSM-II's current mixture of Rust traits, registries, HTTP adapters, runtime policy, scripts, environment configuration, and Company OS extension transports.

Sources: [architecture](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/architecture.md), [Cordis primer](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/cordis-primer.md).

### 2. Layered, inspectable runtime profiles

A runtime profile is composed from ordered bundles, then a profile patch, a home patch, and command-line overlays. Rows are replaceable by identity, and `dsh --profile ... --dump-config` prints the exact tree that will boot. Configuration-only hot reload re-composes the live patch layer, while Cordis effect ownership allows unloaded plugins to release their registrations.

This gives operators a concrete answer to “what agent runtime am I actually running?” HSM-II has runtime inventory, runtime policy versions, deployment profiles, tool catalogs, workflow definitions, and many environment-driven switches, but not one canonical effective-composition dump across those sources.

Sources: [architecture profiles and bundles](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/architecture.md), [CLI profile contract](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/apps/cli/README.md), [profile boot implementation](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/apps/cli/src/profile-boot.ts), [composition and HMR tutorial](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/cordis-tutorial/06-composition-and-hmr.md).

### 3. Explicit capability seams and a generated capability graph

Upstream defines a seam as three roles: service definition, provider, and consumer. Filesystem, subprocess, shell, sandbox, storage, LSP, subagent, web, compaction, session persistence, and other capabilities follow that shape. Its generated graph documents service ownership, providers, and consumers, making dependency inversion visible rather than merely conventional.

HSM-II has many corresponding narrow contracts—runtime, transport, tools, extension host, workflows, sandboxing, persistence—but they are not presented through one generated provider/consumer graph.

Sources: [capability-seam explanation](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/architecture.md), [generated capability graph](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/capability-seams.md).

### 4. A clean durable-log/live-interception split

The append-only session log is the source of model history, replay, UI fidelity, forks, resumes, and telemetry. Durable session events are distinct from live interception points such as pre-step, request, stream, and tool waterfalls. Upstream states a strong invariant: model-visible input must be reconstructable from the log. Raw assistant chunks are retained so streams can be replayed faithfully.

HSM-II already has append-only Company OS ledgers, agent events, prompt-digest receipts, run stories, and replay/checkpoint work. Its Company OS authority is stronger, but the reconstructability rule is not expressed as one runtime-wide invariant over every model request.

Sources: [turn flow and session-log contract](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/architecture.md), [agent lifecycle](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/agent-lifecycle.md), [session subsystem](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/subsystems/session.md).

### 5. Package-owned runtime invariant companions

Every workspace package publishes an invariant companion. A central registry owns filtering, lifecycle, attribution, and failure reporting, while the package that owns a behavior owns its executable invariant. Examples cover request reconstruction, tool-call/result pairing, stream grammar, agent status transitions, inbox conservation, compaction pairing, sandbox vocabulary, and workflow/child lifecycle identity. Mechanical checks ensure every package either registers a real invariant or gives a package-specific explanation for having none.

HSM-II has extensive focused tests, drift guards, conformance gates, receipts, and database invariants. It does not have an equally uniform, dynamically selectable runtime-invariant registry attributed to each component.

Sources: [runtime invariant design](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/subsystems/invariants.md), [invariant registry package](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/runtime-diagnostics/invariants/README.md).

### 6. Log-derived projections as pure, versioned folds

Session projection plugins contribute synchronous `init`, `apply`, and `view` functions plus a schema and state version. One framework subscriber drives all projections from committed events, produces consistent-watermark snapshots, and can cache/refold projections without making mutable read models authoritative.

HSM-II has extensive append-only event sourcing, replay, projection repair, checkpoints, and identity guards in PostgreSQL. DeepSeek's reusable lesson is the small, explicit reducer interface and generated carrier contract, not its SQLite implementation.

Source: [session projection subsystem](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/subsystems/session-projection.md).

### 7. First-class keyless LLM/session replay tests

The replay adapter reconstructs model streams from recorded session JSONL, including multi-agent child logs. Override sidecars model throws, hangs, cancellations, and retries. A teardown assertion fails if the runtime consumed fewer or more model calls than the recording. The repository also includes a scriptable OpenAI-compatible fault server.

HSM-II has mocks, deterministic refiner tests, transport conformance, eval artifacts, and durable provider recovery tests, but no comparably general “record a real session once, boot the real agent stack keylessly from that log” test adapter across surfaces.

Sources: [LLM replay adapter](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/test-support/llm-replay/README.md), [LLM mock server package](https://github.com/deepseek-ai/deepseek-harness/tree/47f943859bef60e4160492346772ded9b24f765a/packages/test-support/llm-mock-server).

### 8. Tool-result spill storage instead of irreversible truncation

Oversized tool output can be replaced by a bounded preview plus a private, session-scoped spill locator. This keeps the prompt bounded while preserving a retrievable full result. HSM-II currently has bounded output and context-layer truncation; it does not appear to expose one universal spill contract for every tool result.

Sources: [spill service](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/subsystems/spill.md), [spill policy package](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/spill/spill-policy/README.md).

### 9. Integrated LSP and execution-world substitution

LSP, filesystem, subprocess, terminal, and shell are explicit seams. Swapping filesystem and subprocess providers together can move coding capabilities into a remote sandbox without forking each consumer. HSM-II has an LSP bridge and several sandbox/worker mechanisms, but its LSP surface is narrower and the “one execution world” abstraction is less explicit.

Sources: [capability graph](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/capability-seams.md), [LSP service](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/lsp/lsp/README.md), [LSP tool](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/lsp/tool-lsp/README.md).

### 10. Generated runtime reflection across host/client boundaries

Typert analyzes TypeScript declarations and generates runtime reflection, Zod codecs, remote method contributions, and client/host bindings. This reduces drift between type definitions, runtime validation, dispatch, and client APIs.

HSM-II's JSON schemas, Rust types, JavaScript/Rust extension SDKs, and conformance corpus are stronger at the governed wire boundary, but much is maintained through parallel artifacts. A code-generated catalog could reduce drift without importing Typert itself.

Sources: [Typert subsystem](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/docs/subsystems/typert.md), [generator implementation](https://github.com/deepseek-ai/deepseek-harness/tree/47f943859bef60e4160492346772ded9b24f765a/packages/typert/generator), [API gateway](https://github.com/deepseek-ai/deepseek-harness/blob/47f943859bef60e4160492346772ded9b24f765a/packages/api/gateway/src/index.ts).

## Where HSM-II is already stronger

- Company/tenant/principal authority and PostgreSQL RLS.
- Explicit effect taxonomy, capability grants, receipts, prepared/committed/verified settlement, and reconciliation-required outcomes.
- Global trust separated from tenant admission, canary rollout, promotion, quarantine, and exact rollback.
- Governed workflow definitions with capability, sandbox, egress, context, token, review, and approval policy.
- Canonical runtime convergence across CLI, Console, eval, workers, ACP, and governed external execution.
- Eval packs, KPI scorers, candidate search, Pareto frontiers, validation proof reuse, and review-gated runtime-policy promotion.
- Durable task/project/goal/agent/memory/business ledgers rather than a harness-local session product.

Local evidence: [`UNIVERSAL_EXTENSION_CONTRACT.md`](../company-os/UNIVERSAL_EXTENSION_CONTRACT.md), [`ONE_RUNTIME_API.md`](../company-os/ONE_RUNTIME_API.md), [`EVAL_AND_META_HARNESS.md`](../EVAL_AND_META_HARNESS.md), [`APPEND_ONLY_REPLAY_COMPLETION_MATRIX.md`](../company-os/APPEND_ONLY_REPLAY_COMPLETION_MATRIX.md), and [`workflow-authoring.md`](../company-os/workflow-authoring.md).

## Recommended takeaways

1. **Build an effective runtime composition manifest first.** Produce one redacted JSON document that resolves runtime API version, adapter/provider, tool and skill set, prompt/context contributors, memory policy, sandbox/execution world, persistence, workflow policy, extension versions, and configuration provenance. Add `hsm ... dump-composition` and attach its digest to runs. This is documentation/observability and does not require a new runtime.
2. **Generate a capability seam graph and catalog from source.** For every seam show interface owner, providers, consumers, authority class, effect class, transport, and runtime status. Fail CI on undocumented or orphan providers. This directly helps the current consolidation program.
3. **Add a keyless session replay adapter.** Normalize existing `AgentEvent` JSONL into replayable model streams, support explicit fault overrides, and require exact call consumption. Start with `hsm-agent-runtime` CLI/eval conformance before Company OS.
4. **Introduce universal tool-result spill semantics.** Preserve full oversized results in governed blob/artifact storage while giving the model a bounded preview and capability-scoped locator. Bind spill digest and retention to the tool-result receipt.
5. **Add package/module-owned runtime invariants selectively.** Begin with model-input reconstructability, tool-call/result pairing, one-terminal-per-turn, workflow/child pairing, and sandbox-policy/enforcement agreement. Reuse HSM's existing events and diagnostics rather than introducing Cordis.
6. **Standardize event projections around a small reducer contract.** Apply it first to Console run-story/read models; keep PostgreSQL event ledgers authoritative and treat caches as disposable.
7. **Deepen the LSP seam only if coding-agent evidence justifies it.** Turn the existing LSP bridge into a provider/tool contract sharing the governed execution world. This is lower priority than composition and replay.
8. **Study profile-layer UX, not wholesale hot runtime mutation.** HSM can allow reviewable configuration layers and diffs while retaining activation receipts and rollback gates. Live plugin HMR should not bypass runtime policy or tenant rollout authority.

## Do not copy yet

- Do not replace `hsm-agent-core` or `RuntimeSession` with Cordis. That creates another lifecycle during a consolidation program.
- Do not adopt all 200-plus npm packages or depend on developer-preview APIs.
- Do not copy model-written workflow execution as a security boundary. Upstream explicitly states its worker-thread/Node VM workflow is not containment and escaped code can reach process authority.
- Do not weaken HSM's extension host into ambient in-process plugin authority. Out-of-tree code must remain capability-scoped, tenant-bound, receipt-producing, and host mediated.
- Do not equate profile hot reload with governed rollout. HSM's canary, activation, rollback, verification, and reconciliation controls should remain authoritative.

## Suggested sequence

- **Now / low risk:** composition dump, generated seam graph, replay fixture format, and spill contract design.
- **Next:** runtime-invariant registry pilot and pure projection interface over existing events.
- **Later / evidence-gated:** broader execution-world/LSP provider substitution and reviewable configuration hot reload.
- **Avoid:** wholesale framework migration.

