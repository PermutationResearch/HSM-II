# Company OS governance, ledger, runtime, and resilience architecture

Status: repository-grounded description of the current shared tree, updated
2026-08-24.

Scope: the canonical `hsm_console` / Company OS product. The standalone
`hsm_agent` executable is a separate product-neutral headless distribution; it
does not establish Company OS ledger authority unless an authenticated Company
OS adapter hosts it.

This document is the governance, ledger, runtime, and resilience companion to
the [full architecture and user-flow map](../architecture/HSM_II_FULL_ARCHITECTURE_AND_USER_FLOW.md).
It does not claim that every optional adapter is deployed or that every
aggregate has complete event-replay coverage.

## Architectural rule

> PostgreSQL is the canonical authority for Company OS operational state.
> Admission creates bounded authority for a specific run; sensitive effects
> revalidate that authority where they execute. Receipts preserve authorization,
> dispatch, settlement, and verification evidence, while ambiguous effects
> remain subject to reconciliation. Intelligence may observe and propose, but
> it cannot activate operational changes except through separately approved,
> capability-scoped adapters.

Company OS is therefore a governed, event-backed operating control plane. It
combines authoritative current projections with append-only ledgers where an
aggregate has migrated to replay. Append-only coverage is broad but not
universal. Artifact bytes, repository state, snapshots, and spill payloads may
live outside PostgreSQL; Company OS retains authority through durable
identities, digests, leases, and governed references.

```mermaid
flowchart LR
  F[Forcing<br/>operator · schedule · webhook · signed channel] --> I[Authenticated ingress<br/>Console · HTTP · MCP · native adapter]
  I --> G[Governance<br/>identity · tenant · scope · policy · approval]
  G --> W[Work graph<br/>goals · projects · tasks · dependencies · workflows]
  W --> A[Admission<br/>capacity · budget · risk · capabilities · leases]
  A --> R[Execution<br/>run · worker · model · tools · children]
  R --> X[Governed effect seam<br/>revalidate scope · policy · lease · input digest]
  R --> E[Ordered evidence<br/>events · spend · reviews · outputs]
  X --> C[Effect receipt<br/>prepared → committed → verified / reconcile]
  E --> S[(PostgreSQL<br/>operational authority + event ledgers)]
  C --> S

  S --> D[Intelligence<br/>memory · quality · flywheel · resilience]
  D --> P[Bounded proposal]
  P --> V[Independent verification]
  V --> H[Approval or rejection]
  H --> Q[Separately approved<br/>response policy]
  Q --> B[Capability-scoped adapter]
  B --> L[Current resilience effect:<br/>append-only operator alert]
  L --> S
  S --> M[Post-action measurement]
  M --> D
```

The diagram shows the implemented resilience control path. It deliberately
does not draw approval directly into canonical state: approval authorizes a
specific adapter under a separately approved policy. The current resilience
adapter only appends an operator-inbox alert, and its receipt records
`execution_authority_created = false`. Admission pause, budget hold, provider
failover, task/run mutation, connector delivery, and recovery execution remain
unauthorized until their own adapters, limits, rollback behavior, and tests
exist.

## Runtime and dependency architecture

The product surrounds a small reusable runtime spine. Solid arrows below point
from outer product modules toward dependency-light contracts. Dashed arrows
show runtime I/O or a distribution relationship rather than a crate dependency.

```mermaid
flowchart TB
  U[Company Console · SDK · MCP · authenticated native/external adapter] --> API[hsm_console + company-os-api]
  API --> OS[Company OS modules<br/>identity · admission · policy · ledger · context]
  OS --> AD[Company OS runtime adapter<br/>tenant · journal · governance ports]
  AD --> RS[hsm-agent-runtime::RuntimeSession<br/>ordered observation · cancel · terminal agreement]
  RS --> K[hsm-agent-core<br/>turn ordering · lifecycle · typed events]
  AD --> CTX[hsm-agent-context<br/>bounded transcript · gated compaction]
  AD --> REG[Company OS governed ToolRegistry]
  REG --> TOOLS[hsm-agent-tools<br/>typed capability ABI]
  AD --> TX[hsm-agent-transport<br/>provider-neutral model/tool loop · recovery]
  AD --> HTTP[hsm-agent-provider-http<br/>native · JS Fetch · WASI]
  TX --> K
  HTTP --> TX
  HTTP -. runtime dispatch .-> MODEL[External or local model]
  OS -. operational persistence .-> P[(PostgreSQL Company OS)]
  REG -. governed reads and effects .-> P

  HEADLESS[hsm_agent<br/>standalone minimal distribution] -. product-neutral sibling .-> RS
```

The principal seams are:

| Module | Interface and responsibility |
|---|---|
| `hsm-agent-core` | Accepts prompts and owns strict turn ordering, cancellation, typed events, and exactly one terminal outcome. It owns no provider, tool, store, tenant, or policy implementation. |
| `hsm-agent-runtime` | Presents one surface-neutral session interface across Console, CLI, eval, native, external-worker, and protocol adapters. |
| `hsm-agent-context` | Owns the model-visible transcript, token budgets, truncation receipts, and gate-controlled compaction without I/O or Postgres. |
| `hsm-agent-transport` | Implements provider-neutral attempts, bounded model/tool iteration, retry classification, replay, and reconciliation-required outcomes. |
| `hsm-agent-provider-http` | Adapts generic, OpenAI-compatible, Anthropic, and local protocols to native HTTP, hosted Fetch, or WASI HTTP. |
| `hsm-agent-adapters` | Defines product-neutral memory, persistence, governance, and governed-execution interfaces; concrete Company OS adapters live above it. |
| Company OS modules | Own tenant identity, admission, policy, journals, governed tools, persistence, receipts, and organizational settlement. |

The dependency contract is intentional: Company OS may embed the kernel and
supply adapters, but the kernel must never depend back on Company OS,
PostgreSQL, provider implementations, concrete tool registries, credentials,
or tenancy. See [Authoritative Runtime Inventory](AUTHORITATIVE_RUNTIME_INVENTORY.md)
and [Minimal Runtime](../architecture/HSM_II_MINIMAL_RUNTIME.md).

## Authority, state, and settlement

Every sensitive mutation evaluates the company, authenticated principal,
scope, policy, object identity, idempotency identity, approval requirements,
and current transaction-time authority. Initial admission is not a permanent
permission snapshot: mutation modules revalidate authority in the transaction
or governed adapter that performs the effect.

PostgreSQL row-level security reinforces tenant isolation. The ledger combines:

- current projections for operational reads;
- append-only events for migrated aggregates;
- optimistic aggregate versions and idempotency keys;
- task/run leases, grants, governance and effect receipts;
- source-stream heads, replay watermarks, and drift evidence.

A process exiting successfully, a provider returning text, or a child run
completing does not settle organizational work. Settlement requires the legal
receipt-backed transition for the exact company, task, run, policy, and effect.

Receipt states must remain explicit. `prepared` records intent before dispatch;
`committed` records a dispatch or durable mutation; `verified` records evidence
of finality; `reconcile` means the external outcome is still ambiguous. No
unverified receipt should be summarized as proof that an external effect
completed.

Version names describe different kinds of change and must not be used
interchangeably:

| Version | Meaning |
|---|---|
| Schema version | The payload contract, such as `company_attractor_definition.v2`. |
| Aggregate version | The optimistic sequence of legal transitions for one aggregate. |
| Configuration version | The company-configuration event version that selected an operating definition. |
| Policy version | The approved rule set effective for a bounded company, action, and time. |

## Canonical request and effect flow

1. An operator or external system enters through an authenticated Company OS
   adapter. The standalone `hsm_agent` path is outside this authority plane.
2. Planning creates or selects work; it does not authorize execution.
3. Admission checks identity, tenant, policy version, capacity, budget, risk,
   human gates, capabilities, task/run identity, and leases transactionally.
4. Company OS creates a run and execution envelope with bounded authority.
5. `RuntimeSession` accepts the turn and the context composer reads scoped
   company, task, memory, workspace, skill, and policy context.
6. The native worker uses provider-neutral transport for model calls. Tool
   requests cross the governed registry seam, where schema, capability, effect
   class, tenant, policy, lease, and arguments are checked again.
7. Ordered events, tool checkpoints, spend, artifacts, reviews, and receipts
   accumulate during execution; evidence is not merely appended afterward.
8. The runtime emits one typed terminal outcome. Company OS reconciles any
   ambiguous external effects and performs the legal run/task settlement.
9. Read models fold authoritative events for the Console. Dashboards,
   retrieval, graphs, Beads synchronization, and model output remain
   projections or evidence and cannot mint authority.

## Time-coherent intelligence and resilience

The resilience read module opens a tenant-bound `REPEATABLE READ READ ONLY`
transaction and emits `company_state_snapshot_envelope.v1`. Database-backed
values share one transaction time and PostgreSQL snapshot identity. Source
heads, drift coverage, and freshness remain explicit. External provider
observations retain their own evidence time rather than pretending they were
measured simultaneously with the database.

Company-specific operating definitions include descriptive
`company_attractor_definition.v1`, measurable
`company_attractor_definition.v2`, and
`company_minimum_viable_operating_set.v1`. A supervised worker periodically
appends `company_attractor_measurement.v1` distance, basin membership,
convergence velocity, evidence completeness, and stability for measurable v2
definitions. Sampling can miss an excursion that reverses between ticks;
missing metrics remain partial, and measurements cannot open episodes or
change execution.

The resilience state vocabulary is:

```text
healthy → stressed → degraded → collapse_risk → collapsed → recovering
```

Metrics may conservatively derive the first four states. Only durable confirmed
collapse or recovery episodes may assert `collapsed` or `recovering`.
Overshoot, phase-transition, collapse, and recovery episodes use legal
`observed → confirmed → resolved` or `observed → invalidated` transitions.
They are organizational evidence, not pivot or recovery executors.

The system-dynamics terms used by the status model mean:

| Term | Meaning in Company OS |
|---|---|
| Forcing | An operator, schedule, webhook, signed channel, or internal signal that perturbs company state. |
| Attractor | A company-authored operating regime toward which measured conditions should converge. |
| Homeostasis | Preservation or recovery of governed service and truthful state after disruption. |
| Carrying capacity | Load the company can sustain without violating authority, concurrency, budget, or capability constraints. |
| Overshoot | An observed excursion beyond a declared sustainable limit. |
| Phase transition | A durable record of movement between operating regimes, not an automatic pivot. |
| Tipping point | A versioned owner-defined threshold whose observed crossing changes a decision or escalation state. |
| Trophic chain | Exact resource lineage from forcing and work through agent/tool/provider/human inputs to output and value evidence. |
| Collapse | Confirmed durable loss of minimum viable operation; analytical metrics stop at `collapse_risk`. |

## Current shared-tree capability status

The following table is volatile implementation status, not a timeless
architectural invariant. Release claims require committed build and deployment
evidence in addition to this shared-tree description.

| Area | Current capability | Deliberate limit or remaining gap |
|---|---|---|
| Carrying capacity | `company_capacity_vector.v1` exposes execution slots, budget, skills, human review, provider quota, queue/SLA, memory growth, and quality separately; no opaque composite score. | Only execution and configured budget have authoritative ceilings. Other limits remain partial or unknown. |
| Attractor | Measurable v2 definitions are sampled into v1 distance, basin, convergence, completeness, and stability measurements. | Sampled, v2-only, advisory, and unable to mutate authority. |
| Durable episodes | Overshoot, phase transition, collapse, and recovery records carry snapshot evidence, optimistic versions, idempotency, and definition references. Independently approved overshoot detectors may automatically append only the initial evidence-bound `observed` transition. | Detection is periodically sampled, cannot confirm or resolve its own diagnosis, and cannot execute a pivot, intervention, or recovery. |
| Provider evidence | Snapshot headers bind company, evidence time, expected observation count, and child observations; the broker binds evidence to the admitted run grant. | The producer observes the selected run/provider; a fleet-wide collector is still missing. |
| Thresholds | Nine owner families share comparator-aware projection, append-only observed side changes, untruncated per-key/version latest crossings, and keyset history retrieval. | Reconciliation is sampled and can miss a crossing that reverses between ticks. |
| Output attribution | Exact terminal output/run identity links agents, tools, providers, models, skills, memory, human effort, spend, quota, artifacts, and exactly matched value evidence. | Evidence without exact output identity remains unattributed; timing correlation never becomes causality. |
| Resilience response | Proposal, independent verification, decision, separately approved response policy, bounded alert receipts, and post-window measurement are durable. | The only executable adapter appends operator alerts. It cannot pause admission, hold budgets, change providers, mutate tasks/runs/policy/grants, deliver connectors, or start recovery. |

The eleven system-dynamics lenses currently classify as:

| Status | Count | Lenses |
|---|---:|---|
| Implemented | 7 | State, Forcing, Feedback, Attractor, Carrying capacity, Overshoot, Trophic chain |
| Partial | 4 | Homeostasis, Phase transition, Tipping point, Collapse |
| Gap | 0 | — |

The detailed evidence and limits live in the dated
[system-dynamics architecture review](SYSTEM_DYNAMICS_ARCHITECTURE_REVIEW_2026-08-23.md).

## Known conformance and delivery boundaries

The repository distinguishes canonical architecture from complete migration.
Legacy lifecycle loops, provider clients, tool registries, and persistence
paths remain inventoried until their retirement gates close. They are not
co-equal Company OS authorities.

Current conformance evidence as of 2026-08-24 is green for the declared
inventory and dependency contract. Running
`CARGO_BUILD_RUSTC_WRAPPER='' RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' node scripts/runtime-inventory-contract.mjs`
reports `passed: true` with no failures. The reviewed contract now records that:

- `hsm-agent-cli` directly consumes the dependency-light typed tool ABI and
  explicitly enabled lazy MCP bridge from `hsm-agent-tools`;
- `hsm-api-contract` uses `sha2` to compute canonical extension-envelope
  digests without depending upward on Company OS; and
- the diagnostic-only `runtime_composition.rs` projector has an explicit
  shrink-only budget of five reads from historical personal-agent state so the
  redacted inventory remains complete without activating that runtime loop.

The ratchet still fails on any sixth diagnostic reference, any upward Company
OS dependency from the reusable crates, or any forbidden default adapter.

Other deliberate gaps remain:

- complete replay coverage is aggregate-specific rather than universal;
- provider observations are run-bound rather than fleet-wide;
- threshold crossing capture is supervised sampling rather than continuous;
- attractor measurement is sampled and advisory;
- non-alert resilience-response adapters are not authorized;
- artifact payloads live in governed external stores or workspaces rather than
  entirely inside PostgreSQL.

## Repository anchors

| Concern | Source |
|---|---|
| Canonical full map | [HSM-II full architecture and user flow](../architecture/HSM_II_FULL_ARCHITECTURE_AND_USER_FLOW.md) |
| Minimal runtime | [HSM-II minimal runtime](../architecture/HSM_II_MINIMAL_RUNTIME.md) |
| Runtime authority and migration | [Authoritative runtime inventory](AUTHORITATIVE_RUNTIME_INVENTORY.md) |
| Interactive architecture map | [`graph.ts`](../../web/company-console/architecture/graph.ts) |
| Company OS implementation | [`src/company_os/`](../../src/company_os/) |
| Resilience read module | [`company_resilience.rs`](../../src/company_os/company_resilience.rs) |
| Attractor definitions and measurement | [`definitions.rs`](../../src/company_os/company_resilience/definitions.rs), [`attractor.rs`](../../src/company_os/company_resilience/attractor.rs) |
| Threshold projection and capture | [`thresholds.rs`](../../src/company_os/company_resilience/thresholds.rs) |
| Output lineage | [`output_lineage.rs`](../../src/company_os/company_resilience/producers/output_lineage.rs) |
| Governed resilience responses | [`commands.rs`](../../src/company_os/company_resilience/commands.rs) |
| Durable schema | [`20260823030000`](../../migrations/20260823030000__company_operating_definitions_and_resilience_episodes.sql), [`20260824010000`](../../migrations/20260824010000__automatic_attractor_dynamics.sql), [`20260824020000`](../../migrations/20260824020000__governed_overshoot_detector_policies.sql) |
