# HSM-II complete system architecture

Status: repository-grounded architecture map as of 2026-08-11.

This map describes the complete HSM-II repository at subsystem level. It shows the canonical Company OS product path, the reusable agent/runtime kernel, the authoritative data and governance boundaries, optional integrations, and supporting evaluation and delivery surfaces. It does not imply that every optional component runs in the default profile.

Editable visual: [`hsm-ii-complete-system.excalidraw`](./hsm-ii-complete-system.excalidraw)

## Complete Mermaid map

Legend:

- solid arrows are canonical/default or authoritative flows;
- dashed arrows are optional, adapter-backed, asynchronous, or supporting flows;
- teal nodes are durable data; red nodes are authority and safety boundaries;
- Postgres is the operational source of truth. Advice, retrieval, graphs, replicas, and eval results do not grant execution authority.

```mermaid
flowchart TB
  classDef surface fill:#dbeafe,stroke:#2563eb,color:#172554,stroke-width:1.5px
  classDef control fill:#fee2e2,stroke:#dc2626,color:#450a0a,stroke-width:1.5px
  classDef runtime fill:#ede9fe,stroke:#7c3aed,color:#2e1065,stroke-width:1.5px
  classDef intelligence fill:#fef3c7,stroke:#d97706,color:#451a03,stroke-width:1.5px
  classDef data fill:#ccfbf1,stroke:#0f766e,color:#042f2e,stroke-width:1.5px
  classDef quality fill:#dcfce7,stroke:#16a34a,color:#052e16,stroke-width:1.5px
  classDef optional fill:#f3f4f6,stroke:#6b7280,color:#111827,stroke-dasharray:5 4
  classDef deploy fill:#e0f2fe,stroke:#0369a1,color:#082f49,stroke-width:1.5px

  Operator((Operator))
  ExternalClient((External client))
  ChannelUser((Channel user))

  subgraph Product["Product and entry surfaces"]
    direction LR
    Console["Company Console\nNext.js workspace + AgentChat"]
    CLI["Native CLI / ACP / daemon"]
    SDK["Python + TypeScript SDK\nOpenAPI + typed schemas"]
    MCP["Company OS MCP server"]
    Gateway["Telegram / Slack / Discord / email / browser gateways"]
    Marketing["Static website + hosted handbook"]
  end

  subgraph Edge["Application edge and composition"]
    direction LR
    NextRoutes["Next.js API routes\nstream shaping + auth proxy"]
    API["hsm_console\nRust / Axum composition service"]
    Contracts["company-os-api + hsm-api-contract\nrequest / response contracts"]
    GatewayCore["Gateway ingress / outbox\nidempotency + delivery receipts"]
  end

  subgraph Authority["Authoritative control plane"]
    direction LR
    Identity["Tenant + principal identity\nbearer / WebAuthn / signed context"]
    TaskOS["Companies / goals / projects / tasks\nDRIs / squads / dependencies / Beads correlation"]
    Workflow["Workflow definitions + frames\nroutines / dynamic plans / forks / waits"]
    Governance["Policy / admission / leases / budgets\nHITL / holds / approvals / kill switches"]
    Receipts["Command provenance\nmutation + external-effect receipts"]
  end

  subgraph Runtime["HSM native execution spine"]
    direction LR
    TurnRouter["Operator turn routing\nwork mode + context budget"]
    RuntimeSession["hsm-agent-runtime RuntimeSession\none lifecycle + ordered events"]
    AgentKernel["hsm-agent-core\nagent state + cancellation + finalization"]
    NativeWorker["HSM native ReAct worker\nplanning + governed tool loop"]
    Tools["Capability-gated tool registry\ncompany_* / workspace / browser / session"]
    Transport["hsm-agent-transport + adapters\nmodel / vendor / external worker protocols"]
    Sandbox["Execution boundary\nDocker or opt-in SRT / executor"]
  end

  subgraph Knowledge["World model and intelligence layer"]
    direction LR
    Context["Context composer\ncompany + task + persona + policy"]
    Memory["HSM memory engine\nshared/private memory + provenance"]
    Retrieval["Hybrid retrieval\nvector + text + graph + rerank + citations"]
    Workspace["Workspace catalog / files / artifacts\nsnapshots / document parsing / hashline"]
    Skills["Canonical company_skills\non-disk SKILL.md import/export"]
    Advisory["Search / selector / goal graph / CXO insights\nscenario + economics + recommendations"]
  end

  subgraph Ledger["Durable state and evidence"]
    direction LR
    Postgres[("Postgres primary\ncompany-scoped operational ledger")]
    Events[("Append-only event streams\nprovenance + schema registry + anchors")]
    Projections[("Read-optimized projections\nreplay / drift / repair checkpoints")]
    Blob[("Blob / object storage\nartifacts + snapshot payloads")]
    Repo[("Repository + isolated workspaces\nVCS broker + file leases")]
    Beads[("Beads / br-bv external task trail\noutbox + governed settlement")]
  end

  subgraph Quality["Observability, evaluation, and governed improvement"]
    direction LR
    Telemetry["Run events / logs / traces\ntool-cycle journal + status"]
    Review["Review intelligence\nverifier / calibration / annotations"]
    Eval["Eval packs / harnesses / GEPA\nscenario lab + quality scoring"]
    Ratchet["Promotion gates + quality ratchet\ncanary / rollback / anti-lock-in"]
    Improve["Failure capture -> proposal -> replay\nmanual apply -> measure -> rollback"]
  end

  subgraph External["Optional providers, adapters, and intelligence sources"]
    direction LR
    Models["OpenRouter / Ollama / OpenAI-compatible\nmodel + embedding + rerank providers"]
    Vendor["Codex / Claude Code / Gemini / OpenCode\nvendor CLI lane"]
    ExtWorker["RLM REPL / coding worker / executor\nClaude-Ax + agent-chat harnesses"]
    Connectors["Connector accounts + OAuth / secrets\nBaseLayer + business systems"]
    Intel["codegraph / GraphJin / graphify / OSINT\nReferenceAtlas / SearXNG"]
    TransportSvc["Gateway transport worker\nplatform SDKs carry bytes only"]
  end

  subgraph Delivery["Local-first delivery and supporting surfaces"]
    direction LR
    Launcher["scripts/company-os-up.sh\ncanonical one-command launcher"]
    Compose["Docker Compose profile\nPostgres bootstrap + API + Console"]
    Process["Host-process profile\nAPI :3847 + Console :3050"]
    NativeBridge["company_os_native Rustler NIF\nthin optional BEAM bridge"]
    Research["Research crate + eval/meta/outer loops\noffline artifacts; no live authority"]
    Observability["Tracing / OTLP / logs / health\nreadiness + runtime inventory"]
  end

  Operator --> Console
  Operator --> CLI
  Operator --> MCP
  ExternalClient --> SDK
  ChannelUser --> Gateway
  Operator -.-> Marketing

  Console --> NextRoutes --> API
  CLI --> API
  SDK --> API
  MCP --> API
  Gateway --> GatewayCore --> API
  API --> Contracts

  API --> Identity
  API --> TaskOS
  API --> Workflow
  API --> Governance
  Identity --> Governance
  Governance --> Receipts
  TaskOS --> Receipts
  Workflow --> Receipts

  API --> TurnRouter --> RuntimeSession --> AgentKernel --> NativeWorker
  NativeWorker --> Tools
  NativeWorker --> Transport
  Tools --> Sandbox
  Governance --> RuntimeSession

  TurnRouter --> Context
  Context --> Memory
  Context --> Workspace
  Context --> Skills
  Context --> Retrieval
  Retrieval --> Advisory
  Tools --> Memory
  Tools --> Workspace
  Tools --> Skills

  TaskOS --> Postgres
  Workflow --> Postgres
  Governance --> Postgres
  Receipts --> Postgres
  Memory --> Postgres
  Skills --> Postgres
  Advisory --> Postgres
  Postgres --> Events
  Events --> Projections
  Projections --> Postgres
  Workspace --> Blob
  Workspace --> Repo
  TaskOS <--> Beads

  RuntimeSession --> Telemetry
  Tools --> Telemetry
  Telemetry --> Postgres
  Telemetry --> Review --> Eval --> Ratchet
  Ratchet -.->|governed promotion only| Skills
  Ratchet -.->|approved runtime policy| Governance
  Telemetry --> Improve
  Improve --> Review
  Improve -.->|default manual / gated| Skills

  Transport -.-> Models
  Transport -.-> Vendor
  RuntimeSession -.-> ExtWorker
  Tools -.-> Connectors
  Retrieval -.-> Intel
  GatewayCore -.-> TransportSvc
  Connectors --> Postgres

  Launcher --> Compose
  Launcher --> Process
  Compose --> Postgres
  Compose --> API
  Compose --> Console
  Process --> API
  Process --> Console
  NativeBridge -.-> API
  Research -.-> Eval
  API --> Observability
  RuntimeSession --> Observability

  class Console,CLI,SDK,MCP,Gateway,Marketing surface
  class Identity,TaskOS,Workflow,Governance,Receipts control
  class TurnRouter,RuntimeSession,AgentKernel,NativeWorker,Tools,Transport,Sandbox runtime
  class Context,Memory,Retrieval,Workspace,Skills,Advisory intelligence
  class Postgres,Events,Projections,Blob,Repo,Beads data
  class Telemetry,Review,Eval,Ratchet,Improve quality
  class Models,Vendor,ExtWorker,Connectors,Intel,TransportSvc optional
  class Launcher,Compose,Process,NativeBridge,Research,Observability deploy
```

## Canonical end-to-end operating loop

```mermaid
sequenceDiagram
  autonumber
  actor O as Operator
  participant UI as Company Console / client
  participant API as hsm_console
  participant DB as Postgres ledger
  participant RT as RuntimeSession + native worker
  participant T as Governed tools
  participant Q as Verifier / promotion gates

  O->>UI: Submit intent
  UI->>API: Authenticated company-scoped request
  API->>DB: Resolve identity, task, policy, context, and version
  DB-->>API: Authoritative eligible state
  API->>RT: Admit surface-tagged turn with budgets and cancellation
  RT->>DB: Read bounded memory, workspace, skills, and policy context
  loop ReAct tool cycle
    RT->>T: Capability-scoped tool call
    T->>DB: Transactional mutation or evidence read
    DB-->>T: Result + immutable event / receipt
    T-->>RT: Structured observation
  end
  RT->>DB: Finalize run, artifacts, telemetry, and terminal outcome
  DB-->>UI: Verified current projection + evidence
  UI-->>O: Outcome, evidence, owner/DRI, and next decision
  DB->>Q: Traces, failures, grades, and review evidence
  Q-->>DB: Inert proposal, governed promotion, or rollback receipt
```

## Architectural invariants

1. **One operational authority.** Postgres Company OS, scoped by `company_id`, decides legal state transitions. Read models, Beads synchronization, intelligence graphs, model output, and dashboards cannot mint authority.
2. **One runtime lifecycle.** Product model turns cross `hsm-agent-runtime::RuntimeSession`; lifecycle completion is driver-owned and must agree with typed results and ledger settlement.
3. **Governed effects.** Identity, tenant scope, policy, admission, human gates, leases, budgets, and current database truth are rechecked at mutation and terminal settlement boundaries.
4. **Evidence before promotion.** Traces, evals, selectors, and self-improvement produce evidence or inert proposals. Model-visible skills or runtime-policy changes require explicit promotion gates and rollback records.
5. **Adapters transport; Company OS governs.** MCP, vendor CLIs, gateways, connectors, browser workers, external executors, and optional intelligence sources plug in behind HSM-owned contracts.
6. **Local-first core, optional extensions.** The default product is Company Console + `hsm_console` + Postgres + native worker + company tools. Provider-backed and alternate execution lanes degrade visibly and remain explicit.

## Repository-to-architecture index

| Layer | Primary repository surfaces |
| --- | --- |
| Product UI | `web/company-console/` (canonical); `docs-site/` (handbook). `web_interface/viz/` is retired. |
| Rust composition service | `src/bin/hsm_console.rs`, `src/company_os/`, `src/tools/`, `src/console/` |
| Reusable runtime kernel | `crates/hsm-agent-core/`, `crates/hsm-agent-runtime/`, `crates/hsm-agent-context/`, `crates/hsm-agent-tools/`, `crates/hsm-agent-transport/`, `crates/hsm-agent-provider-http/`, `crates/hsm-agent-adapters/` |
| API and core contracts | `crates/company-os-api/`, `crates/company-os-core/`, `crates/hsm-api-contract/` |
| Persistence | `migrations/`, `src/company_os/*store*`, `src/object_storage.rs`, `src/company_os/workspace_*`, `src/company_os/vcs_*` |
| External services | `services/company-os-mcp-server/`, `services/company-os-gateway-transports/`, `services/executor/`, `services/agent-chat-harness/`, `services/claude-harness/`, `services/company-os-attune/` |
| SDK and schemas | `company-os-sdk/`, `schemas/` |
| Native bridge | `native/company_os_native/` |
| Evaluation and research | `src/eval/`, `src/harness/`, `src/bin/hsm_eval.rs`, `src/bin/hsm_meta_harness.rs`, `research/hsm-research/`, `scripts/meta-harness/` |
| Delivery and operations | `scripts/company-os-up.sh`, `docker-compose.company-os.yml`, `infrastructure/`, `config/`, `docs/company-os/` |

## Scope and truth notes

- This is a logical architecture, not a claim that every box is deployed simultaneously.
- The canonical local-first release spine is the solid path through Company Console, `hsm_console`, Postgres, the HSM native worker, and governed tools.
- OpenRouter is the documented default provider profile but remains a provider dependency; Ollama and other model/provider lanes are alternatives.
- The Claude/Ax harness, RLM REPL, external coding worker, vendor CLI lane, Rustler NIF, graph intelligence sources, and research/meta-harness paths are optional or supporting surfaces.
- Append-only coverage is broad but evolves by aggregate. Current projection rows remain read-optimized caches over the event/replay boundary where that aggregate has been migrated.

## Grounding sources

- `config/company-os-truth.json`
- `docs/company-os/COMPLETE_COMPANY_OS.md`
- `docs/company-os/HSM_NATIVE_SPINE.md`
- `docs/company-os/ONE_RUNTIME_API.md`
- `docs/company-os/world-model-and-intelligence.md`
- `docs/company-os/FLYWHEEL_ANTI_LOCK_IN_CONTRACT.md`
- `docs/company-os/SELF_IMPROVEMENT_CLOSED_LOOP.md`
- `docs/company-os/COMPANY_OS_MCP_SERVER.md`
- `config/COMPANY_OS_INTEGRATIONS.md`
- `Cargo.toml`
- `docker-compose.company-os.yml`
- `scripts/company-os-up.sh`
