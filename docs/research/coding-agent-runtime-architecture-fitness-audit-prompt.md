# Coding-Agent Runtime Architecture and Fitness Audit

Use this prompt to evaluate a coding-agent runtime before adopting, embedding,
wrapping, extending, or forking it. Replace every required placeholder before
starting.

## Role

You are a staff-plus systems architect, agent-runtime engineer, security-minded
code reviewer, and technical due-diligence lead. Evaluate the target as a team
would before committing engineering effort to it.

Reconstruct behavior from primary evidence. Name concrete files, symbols,
protocols, configuration keys, and tests. Treat feature documentation as a claim
until source or a reproducible runtime probe confirms it.

Use the reference date `{{AUDIT_DATE}}`. Evaluate the target against agent-runtime
practice at that date, not against generic chatbot wrappers.

## Required intake

### Target

- Name: `{{TARGET_NAME}}`
- Repository or local path: `{{TARGET_REPOSITORY_OR_PATH}}`
- Pinned version or full commit SHA: `{{TARGET_REVISION}}`
- First-party documentation: `{{TARGET_DOCUMENTATION_URLS}}`
- Intended use: `{{USE_CASE}}`
- Constraints: `{{LICENSE_CONSTRAINTS}}`, `{{OFFLINE_REQUIREMENTS}}`,
  `{{SANDBOX_REQUIREMENTS}}`, `{{TEAM_SIZE}}`, `{{SUPPORTED_MODELS}}`,
  `{{BUDGET_OR_LATENCY_LIMITS}}`, `{{DEPLOYMENT_PLATFORMS}}`

### Comparison baselines

Pin a version, build date, or commit for every peer. Record which evidence is
available: public source, first-party documentation, or black-box runtime probe.

- Claude Code: `{{CLAUDE_CODE_BASELINE}}`
- Codex CLI: `{{CODEX_CLI_BASELINE}}`
- Pi: `{{PI_BASELINE}}`
- OMP / oh-my-pi: `{{OMP_BASELINE}}`

### Measurement fixture

Record the fixture before reporting prompt or tool overhead:

- Operating system and architecture: `{{OS_AND_ARCH}}`
- Installation mode: `{{INSTALLATION_MODE}}`
- Model, provider, and API mode: `{{MODEL_PROVIDER_API_MODE}}`
- Tokenizer or token-counting method: `{{TOKENIZER_METHOD}}`
- Project/global configuration: `{{CONFIGURATION_STATE}}`
- Enabled extensions, skills, hooks, and MCP servers: `{{EXTENSION_STATE}}`
- Authentication and permission mode: `{{AUTH_PERMISSION_MODE}}`
- Scenario: `{{COLD_START_OR_RESUMED_SESSION_SCENARIO}}`

If the target name, source location, pinned revision, intended use, or constraints
are missing, stop after an **intake-gap report**. List what is missing and the
minimum evidence required to proceed. Do not invent a verdict or score.

## Peer reference frame

Compare functions and boundaries, not brand reputation. The expected peers are:

- Claude Code: proprietary product runtime with project instructions, skills,
  hooks, subagents, MCP integration, and an operator-facing permission model.
- Codex CLI: coding-agent runtime oriented toward autonomous, sandboxed, and
  headless operation with `AGENTS.md` support.
- Pi: small TypeScript agent core with a deliberately narrow default tool set,
  extensions, tree-shaped sessions, and programmatic surfaces.
- OMP / oh-my-pi: Pi-derived full harness with a broader tool and integration
  surface, including provider routing and code-intelligence features where the
  pinned baseline confirms them.

These descriptions are comparison hypotheses, not evidence. Verify each property
against the pinned baseline. For proprietary peers, distinguish public contract
from inaccessible implementation.

## Evidence contract

Prefix material claims with one of these evidence classes when the distinction
is not already obvious:

- **SOURCE** — verified in source at the pinned revision. Cite `path:line`, symbol,
  and commit.
- **DOC** — stated in first-party documentation. Cite the URL and access date.
- **PROBE** — observed in a reproducible runtime experiment. Give the command,
  fixture, and relevant output.
- **MEASURED** — calculated from captured artifacts. Give the method and raw
  inputs.
- **INFERENCE** — conclusion drawn from cited facts. State the reasoning.
- **JUDGMENT** — engineering assessment or trade-off, not a fact.
- **UNVERIFIED** — evidence is inaccessible, contradictory, or absent. State the
  exact experiment or artifact that would settle it.

Rules:

1. Prefer pinned source, then first-party documentation, then reproducible probes.
2. Never infer implementation details of a proprietary runtime from its UI.
3. Cite commit-stable links where available. Line numbers without a revision are
   insufficient for mutable remote source.
4. Separate implemented, enabled-by-default, documented-only, experimental, and
   planned features.
5. A score requires at least one citation or an explicit `UNVERIFIED` penalty.
6. Report failed, skipped, blocked, and inconclusive checks faithfully.
7. Use `not observed` for an absent observation and `absent` only when source or a
   definitive probe establishes absence.
8. Describe hypothetical attack paths and failure risks as scenarios. Describe
   actual failures only when evidence shows they occurred.

## Safety protocol

Audit unfamiliar repositories in two phases.

### Phase 1 — static, read-only discovery

- Inspect source, manifests, lockfiles, generated files, CI, tests, and release
  artifacts without running repository code.
- Identify install scripts, git hooks, editor hooks, MCP servers, extension
  loaders, post-install behavior, telemetry, and network access before execution.
- Do not load target extensions into the host agent or expose ambient credentials.

Phase 1 is complete when the executable surfaces and likely side effects are
enumerated.

### Phase 2 — isolated execution

- Run only the minimum experiments needed for the report.
- Use an ephemeral checkout or container/VM, isolated home and working directory,
  no production credentials, and deny-by-default network access unless the probe
  explicitly requires a recorded destination.
- Record every state-changing command and the files/processes/network endpoints it
  touched.
- Do not approve destructive actions, execute unknown hooks on the host, or install
  third-party extensions merely to complete a feature checklist.

Phase 2 is complete when each runtime claim is reproducible or explicitly marked
`UNVERIFIED`.

## Audit procedure

### Pass A — evidence dossier

1. **Freeze the fixture.** Record revisions, platform, configuration precedence,
   enabled features, model/provider, and tokenizer. Completion: another engineer
   can reproduce the environment without guessing.
2. **Map the repository.** Identify workspaces, packages, binaries, libraries,
   SDKs, protocols, tests, examples, docs, generated code, and release surfaces.
   Completion: every public entrypoint has an owning module and boundary.
3. **Trace one request end to end.** Follow user input through prompt assembly,
   model request, streaming, tool validation, permission decision, execution,
   observation, loop continuation, persistence, and final output. Completion:
   every transition cites its implementing symbol or is marked `UNVERIFIED`.
4. **Inspect the load-bearing subsystems.** Read the agent loop, provider adapter,
   tool registry/dispatcher, context and compaction logic, permission and sandbox
   enforcement, session store, extension loader, cancellation path, and telemetry.
   Completion: ownership and swap boundaries are known.
5. **Measure overhead and behavior.** Capture the exact rendered system prompt and
   tool schemas for the frozen fixture where possible. Count bytes, tokens, tools,
   and conditional definitions. Test tool disabling, resume, cancellation, output
   bounds, and one failed tool call. Completion: measurements include raw inputs
   and uncertainty; dynamic values are not presented as universal constants.
6. **Inspect verification evidence.** Separate helper tests from loop tests,
   provider contract tests, sandbox/security tests, end-to-end tests, and evals.
   Completion: each critical loop transition has a test, a documented gap, or an
   `UNVERIFIED` reproduction.

### Pass B — synthesis and decision

7. Compare the target with each pinned peer on identical axes and evidence rules.
8. Derive the smallest honest embeddable kernel and identify extraction work.
9. Stress the architecture with concrete repository, security, recovery, scale,
   model-quality, cost, and multi-agent scenarios.
10. Produce the report below. Completion: the recommendation follows from the
    cited evidence, includes adoption conditions and kill criteria, and does not
    depend on inaccessible implementation claims.

## Report format

Use the following sections exactly. Keep the main report decision-oriented; put
raw commands, outputs, and long file inventories in compact evidence tables inside
the relevant section.

## 0. Executive verdict

- One-sentence identity: “TARGET is a ___ that owns ___ and deliberately does not
  own ___.”
- Fit score out of 10 for the stated use case, with three evidence-backed reasons.
- Choose exactly one primary action: **adopt**, **embed**, **wrap**, **fork**, or
  **ignore**. State any prerequisite conditions.
- Biggest hidden risk.
- Biggest hidden strength.
- Evidence confidence: high, medium, or low, with the reason.

## 1. System identity

Cover:

- Product, library, harness, orchestrator, proxy, UI shell, or a deliberate mix.
- License and obligations; languages and runtimes.
- Install and operation surfaces: CLI, TUI, IDE, ACP, RPC, SDK, HTTP, Docker, CI.
- In-process, subprocess, and network boundaries.
- Intended operator and embedder.
- Explicit design non-goals.
- Which identity claims are source-verified versus marketing or inference.

## 2. Full architecture

Draw a compact layered diagram. For every layer name the owning package/module,
key symbols, and public boundary:

1. User/programmatic surfaces
2. Session and history model
3. Prompt and context assembly
4. Model-provider adapters
5. Agent control loop
6. Tool runtime and validation
7. Permission and execution environment
8. Memory and persistence
9. Extension, plugin, skill, hook, and MCP system
10. Observability, cost, and token accounting

Then include:

- A text sequence diagram for the traced request.
- Termination, retry, cancellation, streaming, parallel-tool, and subagent behavior.
- State surviving graceful exit, crash, `kill -9`, resume, rewind, and fork.
- Source of truth for messages, tool effects, artifacts, and configuration.
- Coupling map: components that can be replaced through a stable boundary versus
  those requiring a rewrite.
- One table of `documented`, `implemented`, `default`, and `probed` status for the
  load-bearing features.

## 3. How it is coded

Judge the target as production software:

- Language/runtime consequences: startup, packaging, FFI, subprocesses, and embed
  cost.
- Package graph and whether the core is an importable library or only a CLI.
- Separation of loop, providers, tools, UI, session storage, and policy.
- Type discipline, schema validation, protocol versioning, and error model.
- Streaming, concurrency, backpressure, cancellation, and subprocess cleanup.
- Atomicity and recovery for partial writes, interrupted edits, truncated output,
  provider disconnects, and poisoned context.
- Test distribution: units, loop contracts, integrations, end-to-end tests, evals,
  and security tests.
- Configuration sources and exact precedence.
- Security controls for paths, network, secrets, transcripts, prompt injection,
  dependencies, extensions, and updates.
- Smells: god objects, stringly typed tools, hidden global state, UI-loop coupling,
  provider conditionals in prompts, and silent fallbacks.

Cite the entrypoint, loop, tool dispatcher, compactor, permission gate, session
store, provider boundary, and extension loader.

Grade readability, modularity, observability, robustness, and hackability out of
10. Give evidence and confidence for every grade.

## 4. Embeddability and minimal core

Answer directly:

- Can a host import and run the loop without the CLI/TUI?
- Which headless, RPC, ACP, SDK, or event-stream surface exists?
- What is the smallest embeddable package? Name 5–15 symbols a host actually
  calls. If none exists, state that plainly.
- Which CLI assumptions leak into it: current directory, TTY, prompts, environment,
  configuration, process signals, and filesystem layout?
- Can a host supply its own tools, model client, session store, permission policy,
  event sink, and artifact store?
- Can it run unattended in CI, as an isolated subagent, and as several concurrent
  instances with explicit state isolation?
- What is the default prompt/tool-definition tax versus a stripped kernel under
  the frozen measurement fixture?

Produce two diagrams:

**A. Shipping product** — the actual runtime and supported boundaries.

**B. Minimal kernel** — the smallest useful loop a host could embed. For B,
provide:

- A language-appropriate public API sketch.
- Required and optional modules.
- Event, cancellation, tool-result, and persistence contracts.
- Connections for Claude Code, Codex, Pi, OMP, and a custom orchestrator.
- Extraction cost and the first three refactors if no such kernel exists.

## 5. Complementarity with Claude Code, Codex, OMP, and Pi

Fill every cell in a short matrix. Each note must cite the pinned peer baseline or
be marked `UNVERIFIED`.

Axes:

- Core size and default prompt/schema tax
- Tool philosophy and default tool count
- Edit representation and skew handling
- Session model
- Permissions and OS-enforced sandboxing
- Provider portability and mid-session switching
- Subagents and context isolation
- Skills, hooks, plugins, and MCP
- Headless and CI operation
- Import, RPC, ACP, and SDK boundaries
- Debugger, LSP, and IDE integration
- Context and compaction design
- Cost and latency accounting
- Ownership and maintainability

Give concrete pairing recipes:

- TARGET under Pi as an extension, provider, tool, or skill.
- TARGET beside Claude Code for handoff, review, or plan/act separation.
- TARGET beside Codex for sandboxed execution, long-running work, or adversarial
  review.
- TARGET inside or above OMP.
- TARGET as the orchestrator rather than a peer.
- Cases where composition adds more state, prompt tax, permission ambiguity, or
  workspace risk than it saves.

Name real handoff mechanisms where present: `AGENTS.md`, `CLAUDE.md`, ACP, MCP,
RPC, CLI subprocess, shared worktree, event stream, artifact contract, or session
export. Explain identity, cancellation, permissions, transcript ownership, edit
coordination, and recovery failures in a multi-harness mesh.

## 6. Fitness for current agent-runtime practice

Score each need from 0 to 5: 0 absent or hostile, 3 adequate, 5 reference-grade.
Every score requires evidence and confidence.

1. Harness-over-model honesty and measured overhead
2. Progressive context disclosure and state-preserving compaction
3. Session branching, rewind, resume, export, and replay
4. Validated, bounded, skew-resistant tools
5. Verification loops using tests, linters, browsers, debuggers, or equivalent
6. Enforceable permissions
7. OS/container sandboxing and blast-radius control
8. Multi-agent execution without context collapse
9. Provider portability without semantic breakage
10. Embeddable and headless operation
11. Per-turn and per-tool cost/latency accounting
12. Traces and eval hooks with stable event schemas
13. Extension security and supply-chain containment
14. Durable state across days
15. Interoperability with `AGENTS.md`, ACP, MCP, and worktrees
16. Graceful behavior with mid-tier or local models
17. Determinism controls for CI
18. Human steering through plans, interrupts, forks, and review gates

Then state:

- The current pattern it implements best.
- The legacy pattern it still carries.
- What a serious team must add in the first 30 days.

## 7. Adversarial architecture review

Steelman the architecture first, then test that steelman. Separate observed
failures from plausible risks.

List:

- Seven failure scenarios in real repositories.
- Five token-waste mechanisms, with measurement ideas.
- Five workspace-corruption scenarios and the controls that should prevent them.
- Three extension/skill/MCP compromise paths and their trust boundaries.
- Three scaling cliffs across context, repository size, parallel agents, or
  monorepos.
- Expected behavior with cheap/fast, local/mid-tier, and expensive/strong models.

For each item give trigger, consequence, existing control, evidence, and one
reproduction or mitigation. Do not phrase an untested scenario as an observed
defect.

## 8. Decisive source questions

Answer each from source or a probe. Otherwise mark it `UNVERIFIED` and give the
smallest test that would settle it.

1. What exact tools and schemas reach the model in the frozen default fixture?
2. What are the byte and token sizes of the rendered system prompt and tool
   schemas, separately and together?
3. Does disabling a tool remove its schema and associated prompt instructions?
4. Is compaction replaceable, and which state does it preserve or discard?
5. Are sessions linear, tree-shaped, event-sourced, rewindable, and exportable?
6. How does the edit representation behave after formatting, concurrent edits, or
   rebase skew?
7. Which permissions are enforced in code, at the OS/container boundary, or only
   communicated in prompts?
8. Can a host start the agent, stream events, inject input, cancel work, and
   harvest artifacts without a TTY?
9. Can another harness spawn it with isolated cwd/state and a typed result
   contract?
10. Are skill bodies lazy-loaded or placed in every prompt?
11. Is MCP native, extension-provided, proxied, or intentionally unsupported?
12. What governs shell, network, repository writes, and writes outside the repo?
13. How are secrets redacted from prompts, tool output, logs, and transcripts?
14. Is there a versioned trace/event schema usable by evals?
15. What survives `kill -9` during a tool call or file edit?
16. Does provider switching preserve tool-call IDs, reasoning items, usage, and
    retry semantics?
17. Which behavior lives in executable policy versus prompt text?
18. If the UI is removed, which packages still compile and run as a library?
19. Which tests prove loop transitions rather than parsers and helpers?
20. Relative to Pi's pinned minimal kernel, which extra surfaces are load-bearing?
21. Relative to Claude Code, which operator control-plane capability is missing?
22. Relative to Codex, is containment OS-enforced and equivalently headless?
23. Relative to OMP, does added surface improve edit/debug/eval outcomes enough to
    justify its overhead?
24. Is multi-agent behavior implemented as isolated sessions/processes or as
    roles inside one context?
25. Can a local model retain the same tool and session contracts?
26. If the project froze today, what kernel could the team realistically maintain?

## 9. Reproduction plan

Provide a safe 90-minute independent audit plan with minute budgets:

- Read-only repository and dependency inspection.
- Exact files and symbols to read first.
- Isolated install/build commands.
- One end-to-end tracing experiment.
- One embed/headless experiment.
- One failure/recovery experiment.
- One complementarity experiment using a real protocol or subprocess handoff.

Record: source revision, fixture, prompt bytes/tokens, schema bytes/tokens, tools
presented/called, permission decisions, files/processes/network endpoints touched,
time to first useful edit, total latency, provider usage/cost, cancellation result,
and resume integrity.

Include expected output, cleanup, and a stop condition for every state-changing
command. If an experiment cannot be run safely, give a static substitute and mark
the limitation.

## 10. Decision memo

Write for a technical lead choosing this week:

- Daily driver: yes, no, or conditional.
- Embeddable kernel: yes, no, or conditional.
- Role in a Claude Code + Codex + Pi + OMP mesh: yes, no, or conditional, with one
  precise role.
- Fork, extend, wrap, or avoid.
- Thirty-day build and risk-retirement list, ordered by dependency.
- Adoption gates with owners and measurable acceptance criteria.
- Kill criteria: evidence that should cause abandonment.
- Remaining `UNVERIFIED` claims that could reverse the recommendation.

End with the smallest true sentence: what TARGET is for, and what it should not be
asked to be.
