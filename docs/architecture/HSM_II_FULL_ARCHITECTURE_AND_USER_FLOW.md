# HSM-II full architecture and user flow

Status: repository-grounded Mermaid map, updated 2026-08-13.

This is the complete current product map for HSM-II / Company OS. It connects
the human and machine entrypoints to the authoritative Company OS ledger, the
single canonical runtime lifecycle, dynamic tool registration, model/provider
adapters, governed effects, evidence, and the user-visible outcome.

The focused governance, ledger, runtime-seam, and resilience explanation is in
[Company OS governance, ledger, runtime, and resilience architecture](../company-os/COMPANY_OS_GOVERNANCE_LEDGER_RUNTIME_AND_RESILIENCE.md).

The map uses the repository's design vocabulary: a **module** exposes an
**interface** at a **seam**; concrete providers are **adapters**. Postgres and
the Company OS ledgers remain authoritative. Intelligence, projections,
Beads, model output, dashboards, and eval results can produce evidence or
proposals, but cannot mint authority.

## Complete architecture map

Legend:

- solid arrows: canonical request, execution, persistence, or authority flow;
- dashed arrows: optional, migration-only, advisory, diagnostic, or external flow;
- red: authority and safety; purple: runtime; teal: durable state; amber:
  intelligence/context; green: quality/evidence; blue: user surfaces.

```mermaid
flowchart TB
  classDef surface fill:#dbeafe,stroke:#2563eb,color:#172554,stroke-width:1.5px
  classDef authority fill:#fee2e2,stroke:#b91c1c,color:#450a0a,stroke-width:1.7px
  classDef runtime fill:#ede9fe,stroke:#7c3aed,color:#2e1065,stroke-width:1.5px
  classDef context fill:#fef3c7,stroke:#d97706,color:#451a03,stroke-width:1.5px
  classDef data fill:#ccfbf1,stroke:#0f766e,color:#042f2e,stroke-width:1.5px
  classDef quality fill:#dcfce7,stroke:#16a34a,color:#052e16,stroke-width:1.5px
  classDef optional fill:#f3f4f6,stroke:#6b7280,color:#111827,stroke-dasharray:5 4
  classDef deploy fill:#e0f2fe,stroke:#0369a1,color:#082f49,stroke-width:1.5px

  Operator(("Operator / DRI"))
  ChannelUser(("Channel user"))
  ExternalClient(("SDK / API caller"))
  Automation(("Trigger / scheduler"))

  subgraph Entry["User and integration entrypoints"]
    direction LR
    Console["Company Console<br/>Next.js workspace + AgentChat"]
    Chat["Agent-chat stream route<br/>turn plan + sidecar status"]
    CLI["hsm_agent CLI / ACP / daemon<br/>NDJSON and host-authenticated adapters"]
    SDK["Python / TypeScript SDK<br/>OpenAPI + typed schemas"]
    McpServer["Company OS MCP server<br/>approval-aware external interface"]
    PersonalEntry["Personal / EnhancedPersonalAgent entry<br/>migration-only surface"]
    GatewayIngress["Gateway ingress<br/>Telegram / Slack / Discord / email / webhooks"]
  end

  subgraph Launch["Local-first launch and deployment"]
    direction LR
    Launcher["scripts/company-os-up.sh<br/>canonical one-command launcher"]
    Config["config/env-files + deployment profile<br/>runtime grants and feature flags"]
    HostOrCompose["Docker Compose or host-process profile"]
    Health["Health / readiness / runtime inventory<br/>optional lane badges"]
  end

  subgraph Edge["Application edge and composition"]
    direction LR
    NextRoutes["Next.js API routes<br/>companyOsServerFetch + stream shaping"]
    HsmConsole["hsm_console<br/>Rust / Axum Company OS API :3847"]
    Contracts["company-os-api + hsm-api-contract<br/>typed request / response / event envelopes"]
    Composition["runtime_composition::current<br/>redacted dump / profile / diff + digest"]
    CapabilityGraph["Generated capability graph<br/>diagnostic source/provider/consumer view"]
  end

  subgraph Authority["Authoritative Company OS control plane"]
    direction LR
    Identity["Tenant + principal identity<br/>bearer / WebAuthn / signed context / RLS"]
    WorldModel["World model<br/>companies, agents, projects, goals, tasks, DRIs"]
    Admission["Task/run admission<br/>scope, task lock, capability refs, leases"]
    RuntimePolicy["Runtime policy<br/>model, tools, context, sandbox, egress, budgets"]
    Workflow["Workflow definitions and frames<br/>routines, dynamic plans, forks, waits, subagents"]
    Governance["Governance and human gates<br/>approvals, holds, kill switches, settlement"]
    Receipts["Mutation and external-effect receipts<br/>prepared → committed → verified / reconcile"]
    RunLedger["Agent run ledger<br/>agent_runs, turn plans, execution envelopes, leases"]
  end

  subgraph Turn["Turn, context, and prompt contract"]
    direction LR
    TurnPlan["TurnPlanV1<br/>work_mode + context_budget + artifact_schema<br/>cheap_grader + promotion_gate"]
    ContextPolicy["Context policy<br/>bounded input, trim, compaction, token budget"]
    ContextComposer["Context composer<br/>company + task + identity + policy + persona"]
    Memory["Memory modules<br/>shared/private facts, provenance, scoped writes"]
    Retrieval["Hybrid retrieval<br/>FTS + vector + graph + rerank + citations"]
    Workspace["Workspace catalog<br/>files, snapshots, documents, artifacts, hashline"]
    Skills["Skill catalog<br/>repo / HSM home / external SKILL.md roots"]
    PromptReceipt["Prompt and model-input receipts<br/>digest + reconstructable evidence"]
  end

  subgraph Runtime["Canonical HSM execution spine"]
    direction LR
    CompanyAdapter["Company OS runtime adapter<br/>tenant scope + journal + governance ports"]
    RuntimeSession["hsm-agent-runtime::RuntimeSession<br/>one lifecycle, ordered observation, cancel"]
    AgentKernel["hsm-agent-core<br/>Agent state, terminal contract, finalization"]
    NativeWorker["HSM native ReAct worker<br/>plan → context → model → tool loop → answer"]
    TurnExecutor["hsm-agent-transport<br/>provider-neutral TurnExecutor + recovery"]
    AgentEvents["Ordered typed AgentEvents<br/>run / model / tool / child / terminal events"]
  end

  subgraph ToolSurface["Capability interface and tool adapters"]
    direction LR
    ToolRegistry["ToolRegistry seam<br/>schema, annotations, capability/effect checks"]
    NativeTools["Native tools<br/>company_* / tasks / memory / workspace / browser / VCS / LSP"]
    PluginManager["PluginManager<br/>enabled manifests + checksum/security validation"]
    McpManifestTools["MCP manifest tools<br/>static names and schemas"]
    McpDiscovery["MCP tools/list discovery<br/>runtime-only additions; deferred in static dump"]
    OpsTools["Operations tools<br/>read_operations + list_tickets"]
    SkillTools["Skill tools<br/>skills_list + skill_md_read + skill_resource_read"]
    SkillCatalog["SkillMdCatalog<br/>progressive disclosure and resource policy"]
    ConnectorTools["Connector adapters<br/>OAuth / credentials / business systems"]
    PersonalRegistry["EnhancedPersonalAgent ToolRegistry<br/>separate legacy loop"]
    RemoteMcpProviders["Remote MCP providers<br/>manifest endpoints + tools/list"]
    Sandbox["Governed execution world<br/>Docker default; SRT / executor opt-in"]
    Spill["Governed tool-result spill<br/>bounded preview + private locator + digest"]
    ExternalWorkers["External worker adapters<br/>executor / browser / coding / vendor lanes"]
  end

  subgraph Providers["Model and external provider adapters"]
    direction LR
    ModelGateway["Company model gateway<br/>credential scope, quota, provider policy"]
    ProviderChain["Canonical provider composition<br/>OpenRouter, OpenAI, SGLang, vLLM,<br/>Anthropic, xAI, Gemini, Ollama"]
    OpenRouter["OpenRouter<br/>optional cloud lane"]
    Ollama["Ollama provider slot<br/>canonical transport fallback"]
    EnhancedAgent["EnhancedPersonalAgent<br/>migration-only separate path"]
    EnhancedOllama["OllamaClient<br/>native personal-agent path"]
    VendorLane["Codex / Claude-Ax / Gemini / OpenCode<br/>explicit adapter-backed lanes"]
  end

  subgraph Durable["Authoritative durable state and evidence"]
    direction LR
    Postgres[("Postgres Company OS<br/>RLS-scoped operational source of truth")]
    EventLedgers[("Append-only event ledgers<br/>run events, receipts, schema anchors")]
    ReadModels[("Replayable projections<br/>watermarks, drift checks, repair checkpoints")]
    BlobStore[("Blob / object storage<br/>artifacts, snapshots, spill payloads")]
    RepoWorkspaces[("Repository and isolated workspaces<br/>VCS broker, leases, worktrees")]
    BeadsTrail[("Beads / br-bv task trail<br/>outbox and governed settlement")]
  end

  subgraph Quality["Observability, verification, and governed improvement"]
    direction LR
    Telemetry["Telemetry and traces<br/>logs, tool-cycle journal, spend, status"]
    Diagnostics["Runtime diagnostics<br/>package invariants + N/A + pure projections"]
    Review["Verifier and review intelligence<br/>calibration, annotations, separate checks"]
    Eval["Eval packs and harnesses<br/>GEPA, scenario lab, replay, quality scoring"]
    Promotion["Promotion gates<br/>canary, approval, quarantine, exact rollback"]
    Improve["Failure → proposal → replay → measure<br/>skill / memory / policy changes remain inert"]
  end

  subgraph Outcomes["User-visible outcomes"]
    direction LR
    Stream["Live stream<br/>progress, tool events, assistant text"]
    RunView["Run / task view<br/>terminal status, evidence, DRI, next decision"]
    Artifact["Verified artifacts<br/>briefs, patches, snapshots, citations"]
    Notification["Notifications and external delivery<br/>receipts and retry state"]
  end

  Operator --> Console
  Operator --> CLI
  Operator --> McpServer
  Operator -.-> PersonalEntry
  ChannelUser --> GatewayIngress
  ExternalClient --> SDK
  Automation --> HsmConsole

  Launcher --> Config --> HostOrCompose
  HostOrCompose --> HsmConsole
  HostOrCompose --> Console
  HostOrCompose --> Postgres
  HsmConsole --> Health
  Config -.-> Composition

  Console --> Chat --> NextRoutes
  CLI --> HsmConsole
  SDK --> HsmConsole
  McpServer --> HsmConsole
  PersonalEntry -.-> EnhancedAgent
  GatewayIngress --> HsmConsole
  NextRoutes -->|authenticated server fetch| HsmConsole
  HsmConsole --> Contracts
  HsmConsole -.-> Composition
  Composition -.-> CapabilityGraph
  Composition -.-> ProviderChain
  Composition -.-> ToolRegistry
  Composition -.-> PluginManager
  Composition -.-> OpsTools
  Composition -.-> SkillCatalog
  Composition -.-> EnhancedAgent

  HsmConsole --> Identity
  HsmConsole --> WorldModel
  HsmConsole --> Admission
  HsmConsole --> RuntimePolicy
  HsmConsole --> Workflow
  HsmConsole --> Governance
  Identity --> Admission
  WorldModel --> Admission
  RuntimePolicy --> Admission
  Workflow --> Admission
  Governance --> Admission
  Admission --> Receipts
  Admission --> RunLedger

  Chat --> TurnPlan
  TurnPlan --> Admission
  Admission --> CompanyAdapter
  CompanyAdapter --> RuntimeSession
  RuntimeSession --> AgentKernel --> NativeWorker
  RuntimeSession --> TurnExecutor
  RuntimeSession --> AgentEvents
  NativeWorker --> ContextPolicy --> ContextComposer
  ContextComposer --> Memory
  ContextComposer --> Retrieval
  ContextComposer --> Workspace
  ContextComposer --> Skills
  ContextComposer --> RuntimePolicy
  ContextComposer --> TurnPlan
  ContextComposer --> PromptReceipt
  PromptReceipt --> Receipts

  NativeWorker --> ToolRegistry
  NativeTools --> ToolRegistry
  PluginManager --> McpManifestTools --> ToolRegistry
  McpDiscovery -.-> ToolRegistry
  McpManifestTools -.-> RemoteMcpProviders
  McpDiscovery -.-> RemoteMcpProviders
  OpsTools --> ToolRegistry
  SkillCatalog --> SkillTools --> ToolRegistry
  ConnectorTools --> ToolRegistry
  NativeTools -.-> PersonalRegistry
  McpManifestTools -.-> PersonalRegistry
  OpsTools -.-> PersonalRegistry
  SkillTools -.-> PersonalRegistry
  EnhancedAgent -.-> PersonalRegistry
  PersonalRegistry -.-> EnhancedAgent
  NativeWorker --> Sandbox
  ToolRegistry --> Sandbox
  ToolRegistry --> Spill
  Sandbox --> ExternalWorkers
  ToolRegistry --> Memory
  ToolRegistry --> Workspace
  ToolRegistry --> WorldModel
  ToolRegistry --> ConnectorTools
  ToolRegistry --> Receipts

  TurnExecutor --> ModelGateway --> ProviderChain
  ProviderChain --> OpenRouter
  ProviderChain --> Ollama
  CompanyAdapter -.-> VendorLane
  EnhancedAgent -.->|separate personal-agent path| EnhancedOllama
  EnhancedAgent -.->|migration toward CompanyAdapter| CompanyAdapter

  WorldModel --> Postgres
  Admission --> Postgres
  RuntimePolicy --> Postgres
  Workflow --> Postgres
  Governance --> Postgres
  Receipts --> Postgres
  RunLedger --> Postgres
  Memory --> Postgres
  Workspace --> BlobStore
  Workspace --> RepoWorkspaces
  Skills --> RepoWorkspaces
  ToolRegistry --> Postgres
  EventLedgers -->|authoritative storage| Postgres
  Postgres -->|replay / refold| ReadModels
  ReadModels -.->|read-only projections| RunView
  BeadsTrail <--> WorldModel
  Spill --> BlobStore
  ConnectorTools --> Postgres

  AgentEvents --> EventLedgers
  AgentEvents --> Telemetry
  AgentEvents --> Diagnostics
  Telemetry --> Postgres
  Diagnostics --> Review
  Telemetry --> Review
  Review --> Eval --> Promotion
  Promotion -.->|approved runtime policy only| RuntimePolicy
  Promotion -.->|approved skill/memory proposal| Skills
  Promotion -.->|approved scoped memory| Memory
  Promotion --> Improve
  Improve -.->|manual / governed apply| Promotion
  Promotion -.->|exact predecessor| RuntimePolicy

  Postgres --> RunView
  Receipts --> RunView
  BlobStore --> Artifact
  ReadModels --> Stream
  ReadModels --> Notification
  RunView --> Stream
  Artifact --> Stream
  Stream --> Operator
  RunView --> Operator
  Artifact --> Operator
  Notification --> ChannelUser

  class Operator,ChannelUser,ExternalClient,Automation,Console,Chat,CLI,SDK,McpServer,PersonalEntry,GatewayIngress,Stream,RunView,Artifact,Notification surface
  class HsmConsole,Contracts,Identity,WorldModel,Admission,RuntimePolicy,Workflow,Governance,Receipts,RunLedger authority
  class CompanyAdapter,RuntimeSession,AgentKernel,NativeWorker,TurnExecutor,AgentEvents,ToolRegistry,PersonalRegistry,Sandbox,Spill runtime
  class TurnPlan,ContextPolicy,ContextComposer,Memory,Retrieval,Workspace,Skills,PromptReceipt,SkillCatalog context
  class Postgres,EventLedgers,ReadModels,BlobStore,RepoWorkspaces,BeadsTrail data
  class Telemetry,Diagnostics,Review,Eval,Promotion,Improve quality
  class Launcher,Config,HostOrCompose,Health,Composition,CapabilityGraph deploy
  class PluginManager,NativeTools,McpManifestTools,McpDiscovery,OpsTools,SkillTools,ConnectorTools,RemoteMcpProviders,ExternalWorkers,ModelGateway,ProviderChain,OpenRouter,Ollama,EnhancedAgent,EnhancedOllama,VendorLane optional
```

## Complete operator/user flow

This sequence is the normal path for an actionable request. Conversation-only
turns can stop at the model response, but execution intent follows the same
admission, runtime, evidence, and terminal contracts.

```mermaid
sequenceDiagram
  autonumber
  actor U as Operator / DRI
  participant LAUNCH as company-os-up.sh / profile
  participant UI as Company Console
  participant CHAT as Agent-chat route
  participant API as hsm_console API
  participant AUTH as Identity + admission
  participant DB as Postgres Company OS
  participant RT as RuntimeSession + native worker
  participant CTX as Context composer
  participant MODEL as Model gateway / provider chain
  participant TOOLS as Governed ToolRegistry
  participant WORLD as Sandbox / external adapter
  participant EV as Event + receipt ledgers
  participant VIEW as Projections / run view
  participant Q as Verifier + promotion gates
  participant PERSONAL as EnhancedPersonalAgent
  participant PTOOLS as Separate personal ToolRegistry
  participant PMODEL as OllamaClient

  U->>LAUNCH: Start local-first stack
  LAUNCH->>DB: Start Postgres and apply required migrations
  LAUNCH->>API: Start hsm_console with env/profile contract
  API-->>UI: Health, readiness, runtime inventory, lane badges
  opt First-run onboarding
    U->>UI: Create company/agent and choose provider lane
    UI->>API: Authenticated onboarding mutation
    API->>AUTH: Validate principal and tenant scope
    AUTH->>DB: Persist company, agent, profile, and initial policy
    DB-->>UI: Company workspace ready
  end

  opt Migration-only personal-agent path
    U->>PERSONAL: Send direct personal-agent request
    PERSONAL->>PTOOLS: Run separate legacy tool loop
    PERSONAL->>PMODEL: OllamaClient local model request
    PMODEL-->>PERSONAL: Text / tool decision
    PTOOLS-->>PERSONAL: Tool result
    PERSONAL-->>U: Response outside canonical Company OS run
  end

  U->>UI: Open workspace, select company/task, submit intent
  UI->>CHAT: POST /api/agent-chat-reply/stream
  CHAT->>CHAT: Classify intent and choose work_mode
  CHAT->>CHAT: Build TurnPlanV1 (budget, artifact schema, grader, promotion gate)
  CHAT->>API: Authenticated execute-worker request
  API->>AUTH: Resolve tenant, principal, task, DRI, capabilities, policy
  AUTH->>DB: RLS-scoped transaction; lock task and check active runs/leases
  DB-->>AUTH: Authoritative eligible state or refusal

  alt Admission refused
    AUTH-->>API: Denied / requires human / missing scope
    API-->>CHAT: Structured refusal with evidence
    CHAT-->>UI: Explain blocker and required operator action
    UI-->>U: No execution was started
  else Admission accepted
    AUTH->>DB: Create running agent_run + execution envelope
    AUTH->>DB: Attach server-owned runtime composition digest
    AUTH->>DB: Install tenant/run-bound spill and lease state
    AUTH->>RT: Admit surface-tagged turn with cancellation and budgets
    RT->>EV: Emit run.started and admission evidence
    RT->>CTX: Request bounded context
    CTX->>DB: Read company/task/policy/memory/workspace/skills under scope
    CTX-->>RT: Prompt context + digest + trim/compaction markers

    loop ReAct tool cycle
      RT->>MODEL: Model request with reconstructable input and tool schemas
      MODEL-->>RT: Tool call, assistant chunk, or final response
      alt Tool call
        RT->>EV: Emit model.call and tool.call
        RT->>TOOLS: Validate schema, capability, effect, tenant, and policy
        alt Tool denied
          TOOLS-->>RT: Structured policy error
          RT->>EV: Emit tool.result(error)
        else Tool admitted
          TOOLS->>WORLD: Execute in governed sandbox / connector / MCP adapter
          WORLD->>DB: Commit Company OS mutation or external-effect receipt
          WORLD->>EV: Append effect evidence and result digest
          WORLD-->>TOOLS: Structured result
          TOOLS-->>RT: Bounded result or spill locator
          RT->>EV: Emit tool.result(success / failure)
        end
      else Final response
        RT->>EV: Emit assistant final candidate
      end
    end

    alt Cancellation, provider failure, or pending handoff
      U->>UI: Cancel / steer / close request
      UI->>API: Authenticated cancellation
      API->>RT: Cancel and drain observer
      RT->>EV: Emit one failed/cancelled terminal event
      RT->>DB: Set terminal run state; reconcile ambiguous effects if needed
    else Normal completion
      RT->>EV: Emit exactly one run.completed terminal event
      RT->>DB: Set terminal run/task state and settle receipts
    end

    EV->>DB: Persist ordered events, prompt digest, telemetry, artifacts, receipts
    EV->>VIEW: Fold disposable projections with watermark
    VIEW-->>UI: Authorized run status, evidence, DRI, next decision
    UI-->>U: Stream answer, artifact links, tool trace summary, and outcome
    DB->>Q: Provide traces, grades, failures, and review evidence
    Q-->>DB: Inert proposal, human-approved promotion, quarantine, or rollback
  end
```

## Runtime lifecycle and authority state

```mermaid
stateDiagram-v2
  [*] --> Intent
  Intent --> Planned: classify + TurnPlanV1
  Planned --> AdmissionPending: authenticated dispatch
  AdmissionPending --> Refused: scope/policy/lease/HITL denial
  AdmissionPending --> Admitted: task lock + run row + composition digest
  Admitted --> Running: RuntimeSession accepts turn
  Running --> AwaitingModel: model request
  AwaitingModel --> Running: assistant chunk / continuation
  Running --> AwaitingTool: tool call emitted
  AwaitingTool --> Running: tool result / spill locator
  Running --> ChildRunning: governed workflow/subagent child
  ChildRunning --> Running: child completed / failed / cancelled
  Running --> Cancelling: operator or lease cancellation
  Cancelling --> Draining: observer drains ordered events
  Draining --> Cancelled: one failed/cancelled terminal event
  Running --> Completed: final response + terminal agreement
  Running --> Failed: provider/tool/runtime failure
  Running --> ReconciliationRequired: effect outcome ambiguous
  Failed --> ReconciliationRequired: external effect may have committed
  ReconciliationRequired --> Settled: receipt/reconciliation resolves
  ReconciliationRequired --> Quarantined: governance holds execution
  Completed --> Settled: receipts + task/run settlement
  Cancelled --> Settled: receipts + task/run settlement
  Settled --> Projected: read models fold events
  Projected --> [*]
  Refused --> [*]
  Quarantined --> [*]
```

## Dynamic tool and skill registration flow

```mermaid
flowchart LR
  subgraph Sources["Dynamic sources"]
    Native["register_all_tools()"]
    Manifests["Enabled MCP manifests<br/>checksum + security validation"]
    MCPList["Remote MCP tools/list<br/>runtime discovery only"]
    OpsConfig["HSMII_HOME / operations.yaml"]
    SkillRoots["Repo, HSM home, HSM_SKILL_EXTERNAL_DIRS<br/>SKILL.md + resources"]
  end

  subgraph Registration["Registration and projection"]
    RuntimeRegistry["Live ToolRegistry<br/>model-facing callable tools"]
    StaticProjection["runtime_composition::current<br/>redacted static projection"]
    SourceRows["tool_sources<br/>declared names, completeness, source"]
    SkillCatalog2["SkillMdCatalog<br/>slug + content/resource policy"]
  end

  Native --> RuntimeRegistry
  Manifests --> RuntimeRegistry
  MCPList -.-> RuntimeRegistry
  OpsConfig --> RuntimeRegistry
  SkillRoots --> SkillCatalog2 --> RuntimeRegistry
  Native -.-> StaticProjection
  Manifests -.-> StaticProjection
  OpsConfig -.-> StaticProjection
  SkillRoots -.-> StaticProjection
  Manifests -.-> SourceRows
  MCPList -.->|deferred_network_tools_list| SourceRows
  OpsConfig -.-> SourceRows
  SkillRoots -.-> SourceRows
  StaticProjection --> SourceRows

  classDef source fill:#fef3c7,stroke:#d97706,color:#451a03
  classDef runtime fill:#ede9fe,stroke:#7c3aed,color:#2e1065
  classDef diagnostic fill:#f3f4f6,stroke:#6b7280,color:#111827,stroke-dasharray:5 4
  class Native,Manifests,MCPList,OpsConfig,SkillRoots source
  class RuntimeRegistry,SkillCatalog2 runtime
  class StaticProjection,SourceRows diagnostic
```

## Authority and evidence rules represented by the map

1. **Postgres Company OS is the operational authority.** RLS-scoped tables,
   task locks, leases, run settlement, receipts, and reconciliation decide
   legal state transitions.
2. **`RuntimeSession` owns the lifecycle seam.** CLI, Console, eval, worker,
   ACP, and external adapters may vary at the seam, but they cannot create an
   independent terminal grammar or second lifecycle authority.
3. **Tools are capability/effect interfaces, not ambient functions.** Native,
   MCP, ops, skill, connector, browser, VCS, and external-worker adapters are
   registered into the governed `ToolRegistry` and rechecked at execution.
4. **Static composition is diagnostic.** MCP network discovery is explicitly
   marked deferred; composition dumps never claim reachability or activate
   policy. The server-owned composition digest is attached at admission.
5. **Advisory diagnostics are honest.** Invariant evidence can be `pass`,
   `fail`, or `not_applicable`; absent optional event fields do not become a
   false pass. Terminal-event checks remain fail-closed.
6. **Promotion is gated.** Traces, evals, selectors, memory, skills, and
   runtime-policy changes produce evidence or inert proposals until review,
   canary, rollback, and receipt gates authorize activation.

## Repository anchors

| Diagram area | Repository anchors |
| --- | --- |
| Product and launch | `scripts/company-os-up.sh`, `web/company-console/`, `src/bin/hsm_console.rs` |
| Contracts and authority | `crates/company-os-api/`, `crates/hsm-api-contract/`, `src/company_os/`, `migrations/` |
| Canonical runtime | `crates/hsm-agent-core/`, `crates/hsm-agent-runtime/`, `crates/hsm-agent-transport/`, `crates/hsm-agent-provider-http/`, `src/company_os/agent_runtime.rs` |
| Agent chat | `web/company-console/app/lib/agent-chat-server.ts`, `src/company_os/http_worker.rs` |
| Context and memory | `src/company_os/context_policy.rs`, `src/company_os/company_memory.rs`, `src/company_os/workspace_catalog.rs`, `src/skill_markdown.rs` |
| Tools | `src/tools/registry.rs`, `src/tools/mcp_bridge.rs`, `src/tools/ops_tools.rs`, `src/tools/skill_md_tools.rs` |
| Separate personal path | `src/personal/enhanced_agent.rs`, `src/ollama_client.rs` |
| Composition and capability projection | `src/company_os/runtime_composition.rs`, `scripts/company-os-capability-graph.mjs` |
| Evidence and diagnostics | `crates/hsm-agent-runtime/src/diagnostics.rs`, `src/company_os/run_execution_events.rs`, `src/company_os/prompt_receipts.rs` |
| Quality and promotion | `src/company_os/trace_store.rs`, `src/company_os/trace_skill_promotion.rs`, `src/company_os/promotion_gates.rs`, `scripts/meta-harness/` |

Canonical companion docs: [`HSM_II_COMPLETE_SYSTEM_ARCHITECTURE.md`](./HSM_II_COMPLETE_SYSTEM_ARCHITECTURE.md), [`COMPLETE_COMPANY_OS.md`](../company-os/COMPLETE_COMPANY_OS.md), [`RUNTIME_COMPOSITION_DUMP.md`](../company-os/RUNTIME_COMPOSITION_DUMP.md), [`ONE_RUNTIME_API.md`](../company-os/ONE_RUNTIME_API.md), and [`world-model-and-intelligence.md`](../company-os/world-model-and-intelligence.md).
