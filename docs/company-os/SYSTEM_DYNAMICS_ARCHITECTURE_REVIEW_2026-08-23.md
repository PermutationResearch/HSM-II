# Company OS system-dynamics architecture review

Status: repository-grounded review of the current shared tree, updated 2026-08-24.

This review asks whether Company OS behaves as an organizational control system, not merely whether it contains the expected services. It applies eleven lenses: state, forcing, feedback, attractor, homeostasis, carrying capacity, overshoot, phase transition, tipping point, trophic chain, and collapse.

The canonical interactive map is `/workspace/~architecture`, authored in `web/company-console/architecture/graph.ts`. Selecting **System dynamics** in its left rail now highlights the modules and paths for each lens and labels the assessment as `implemented`, `partial`, or `gap`.

## Executive verdict

Company OS is strongest as a **truthful, governed execution system**. It now adds company-owned measurable operating definitions, supervised attractor-distance/convergence/stability evidence, independently approved evidence-only overshoot detection, durable organizational episodes, coherent provider evidence, reviewed response records, threshold history, authoritative per-output attribution, and separately approved policy-bounded operator alerts to its time-coherent resilience read model. It remains deliberately weaker as an **autonomous organizational controller**: detector observations and bounded response activation cannot change admission, policy, tasks, runs, grants, connector delivery, or recovery outboxes.

| Status | Count | Lenses |
|---|---:|---|
| Implemented | 7 | State, Forcing, Feedback, Attractor, Carrying capacity, Overshoot, Trophic chain |
| Partial | 4 | Homeostasis, Phase transition, Tipping point, Collapse |
| Gap | 0 | — |

The central architectural fact remains deliberate: `company_resilience_intelligence.v1` composes cross-domain evidence, while the resilience record command appends governed evidence and review history. Independent verification, approval, separately approved policy-bounded operator-alert activation, and measurement are now durable. None of them changes selector scores, admission, runtime policy, tasks, runs, grants, connector delivery, or recovery outboxes. Company OS therefore has **reviewed organizational control with one bounded advisory adapter, without an unapproved autonomous controller**.

## Requested capability delivery

| Requested capability | Concrete Company OS contract | Delivery boundary |
|---|---|---|
| Company-specific attractor and minimum viable operation | Descriptive `company_attractor_definition.v1`, measurable `company_attractor_definition.v2`, and `company_minimum_viable_operating_set.v1` remain governed company configuration. The supervised sampler appends `company_attractor_measurement.v1` distance, basin, convergence velocity, and stability evidence for v2 definitions. | Measurement is advisory and sampled; v1 definitions remain descriptive, missing metric evidence stays partial, and no measurement can open an episode or change execution. |
| Durable collapse, recovery, overshoot, and phase-transition records | Append-only evidence-bound episode aggregates and replay events with legal transitions, optimistic versions, request idempotency, and explicit definition-version references. Approved overshoot detectors may automatically append only the initial `observed` transition. | Confirmation, resolution, pivot, and recovery remain separately governed actions. |
| Time-coherent provider health and quota evidence | A provider snapshot header and exact child count share one evidence time; incomplete snapshots are excluded. The broker recorder binds evidence to the immutable admitted-run grant. | The grant-bound producer observes the selected run/provider. A fleet-wide sampler remains separate work. |
| Independently reviewed proposal → approval → activation → measurement | Durable proposal, independent verification, decision, separately approved response-policy registration, bounded activation receipts, and post-window measurement. | Activation cannot create general execution authority. |
| Complete threshold-crossing history | Nine owner families share comparator-aware projection, append-only observed side changes, untruncated per-key/version last crossings, and complete keyset retrieval of every stored event. | “Complete” applies to observed crossings. Supervised sampling can miss an excursion that reverses between ticks, and the contract discloses that limit. |
| Per-output resource and value attribution | A supervised reconciler joins exact terminal output/run identity to agents, tools, providers, models, skills, memory, human effort, money, time, quota, artifacts, and exactly matched value events. | Evidence without exact output identity stays unattributed; timing correlation is never promoted to causality. |
| Approved, bounded resilience-response actions | Independently approved, versioned, expiring policies constrain the exact action set and per-proposal limit; activation appends operator-inbox alerts and immutable receipts. | Admission pause, budget hold, provider failover, and recovery execution remain recommendations until separately governed adapters exist. |

## Causal model

```mermaid
flowchart LR
  F[Forcing\noperator · MCP · webhook · schedule] --> S[State\nPostgres projections + event streams]
  S --> O[Observation\nstocks · flows · outcomes · drift]
  O --> FB[Feedback\nreplan · promotion · ratchet · kill switch]
  FB --> G[Governed control\npolicy · admission · review]
  G --> E[Execution\nruns · tools · workspaces]
  E --> S

  A[Attractor\ngoals · vision · quality high-water marks] -. constrains .-> G
  C[Carrying capacity\nconcurrency · spend · capability] -. bounds .-> G
  TP[Tipping points\nthresholds · gates · deadlines] -. trigger .-> G
  G -. regime change .-> PT[Phase transition]
  C -. exceeded .-> OS[Overshoot]
  OS -. cascades .-> X[Collapse]
  H[Homeostasis\nreplay · reconcile · recover] -. restores .-> S
```

Solid arrows are implemented causal paths. Dashed relationships exist only partially or as distributed local contracts.

## Lens-by-lens findings

| Lens | Status | What exists now | Architectural limit |
|---|---|---|---|
| State | Implemented | Postgres is canonical operational truth. `company_state_snapshot_envelope.v1` binds its named cross-domain reads to one repeatable-read transaction and includes durable provider snapshots whose header and exact expected observation count share one evidence time. | Drift checking remains partial. The grant-bound producer captures the provider used by an admitted run; there is not yet a fleet-wide collector that guarantees every configured provider was sampled. |
| Forcing | Implemented | Operators, MCP, signed channel transports, connectors, schedules, external adapters, and durable `intelligence_signals` can perturb the task graph through governed edges. | Sources lack a common magnitude, duration, confidence, and exogenous/endogenous taxonomy. |
| Feedback | Implemented | Run feedback and local controllers remain active. Resilience proposals now have a durable proposal → independent verification → approval → separately approved policy-bounded operator-alert activation → measurement lifecycle. | The only executable effect is a durable operator alert; operational mutations remain forbidden. |
| Attractor | Implemented | `company_attractor_definition.v2` adds catalog-bound metrics, comparators, targets, tolerance, weights, basin radius, sampling cadence, convergence window, and stability window. The supervised automation worker appends time-coherent `company_attractor_measurement.v1` evidence and the resilience read model exposes current plus historical distance, basin, convergence velocity, and stability. Descriptive v1 and the minimum operating set remain compatible. | Automatic measurement applies only to measurable v2 definitions and is periodically sampled, so it can miss an excursion that reverses between ticks. Missing evidence produces `partial`/`insufficient_evidence`; measurements cannot open episodes or mutate authority. |
| Homeostasis | Partial | The resilience snapshot consumes company-authored minimum operation/recovery definitions and complete durable provider health/quota snapshots alongside replay, repair, recovery, kill switches, and policy-bounded operator alerts. | Game-day evidence and non-alert operational response execution remain separately governed gaps. |
| Carrying capacity | Implemented | `company_capacity` enforces canonical task slots. `company_capacity_vector.v1` separately exposes execution, budget, skills, human review, provider quota, queue/SLA, memory growth, and quality evidence with no composite score. | Only execution and configured company budget have authoritative ceilings; the other dimensions remain partial or unknown observations. |
| Overshoot | Implemented | Independently approved detector versions evaluate named catalog metrics under explicit freshness, persistence, cooldown, deduplication, open-episode, and missing-evidence rules. A persistent match automatically appends an evidence-bound episode only in `observed`; the read model exposes the exact policy, evaluation, snapshot, definition versions, limitations, and resolution conditions. | Detection is supervised sampling and exists only for explicitly approved policies. It can miss between-tick excursions, cannot confirm itself, and cannot change admission, budgets, routing, tasks, runs, grants, RuntimePolicy, pivots, or recovery. |
| Phase transition | Partial | Durable phase-transition episodes bind old/new regimes, affected capabilities, snapshot evidence, and company definition versions. A new regime expressed as a measurable v2 attractor is automatically observed for convergence and stability after configuration. | Episodes record a regime change but do not execute the pivot, select the new attractor, or activate operational changes. |
| Tipping point | Partial | The projection-only registry now covers capacity, budget, promotion, confidence, risk, deadline, review SLA, provider quota, and quality owners. One supervised reconciler appends initial and real side-change evidence; version-specific last crossings remain available beyond the 200-event read window, and `company_threshold_crossing_history.v1` exposes the complete stored ledger through stable keyset pagination. | Capture is supervised sampling, so a threshold that crosses and returns between reconciliation ticks can be absent. Complete owner-event capture remains the gap; the registry states this explicitly instead of claiming complete history. |
| Trophic chain | Implemented | A supervised producer now derives normalized append-only per-output links from exact terminal frame/run identities, traces, tool-result checkpoints, spend, human effort, provider quota, blob artifacts, and exactly matched value evidence. | Sources that do not record an exact run or output identity remain explicitly unattributed; causality is never inferred from timing alone. |
| Collapse | Partial | Metrics stop at `collapse_risk`; only durable confirmed collapse/recovery episodes can produce `collapsed`/`recovering`. Company-specific minimum operation and reviewed bounded responses are first-class. | Approved policy can surface operator alerts, but pausing admission, holding budgets, failing over providers, or starting recovery still requires a separate governed adapter. |

## Systemic findings

### P1 — Collapse is first-class evidence, not an automatic trigger

The original largest gap was the lack of a shared definition of unacceptable organizational degradation. That gap is now closed at the evidence layer: metrics may identify `collapse_risk`, while a durable confirmed episode is required for `collapsed` or `recovering`.

Recommended contract: a versioned `company_resilience_snapshot.v1` that records critical capabilities, dependency health, minimum viable operating set, current loss-of-complexity indicators, recovery objectives, evidence time, and explicit `healthy | stressed | degraded | collapse_risk | collapsed | recovering` states. Snapshot evidence remains advisory; only a separately approved response policy can authorize the bounded operator-alert adapter.

Implemented follow-through: `src/company_os/company_resilience.rs` emits the snapshot contract, company configuration stores the attractor/MVOS definitions, and the episode ledger records overshoot, transition, collapse, and recovery evidence. None of those records can trigger execution.

### P1 — State is time-coherent with explicit external evidence time

Replay boundaries are extensive and strong. The read model now prevents hidden mixing by stating one database as-of time and retaining a separate evidence time for externally collected provider observations.

Implemented follow-through: the same GET surface uses a tenant-bound `REPEATABLE READ READ ONLY` transaction and returns `company_state_snapshot_envelope.v1` with database time, snapshot identity, source heads, drift coverage, and freshness windows. The latest provider snapshot is included only when its durable header and exact expected provider count match at one evidence time.

### P1 — Feedback is composed, independently reviewed, and policy-bounded

Company OS has reinforcing and damping loops, plus a durable resilience-control record that explains how evidence becomes a bounded proposal, expected effect, rollback criterion, review decision, activation record, and post-change measurement.

The remaining boundary is intentional: direct metric-to-admission mutation would violate the authority model. The first bounded adapter can only append durable operator-inbox alerts. Any future admission, budget, provider-routing, or recovery adapter still requires separate approval and its own limits.

Implemented follow-through: `company_resilience_response_lifecycles.v1` records proposal, independent verification, approval/rejection, policy-bound activation, action receipts, operator alerts, and post-window measurement. A separate append-only policy version must be bound to an independently approved `company_approval_requests` row containing the exact action set, version, effective window, and per-proposal alert limit. Database invariants structurally forbid execution-authority creation.

### P2 — Carrying capacity needs more than concurrency and money

The canonical execution ceiling is real and race-safe. The next capacity model should add scarce skill supply, human-review throughput, provider quotas, queue age/SLA, memory/context growth, and quality degradation. These dimensions should remain separate vectors; a single opaque score would hide which resource is saturated.

Implemented follow-through: `company_capacity_vector.v1` keeps eight dimensions separate and sets `compositeScore` to null. Execution slots and daily budget retain their authoritative owners; skill, review, provider, queue/SLA, memory/context, and quality limitations are reported as partial or unknown rather than invented ceilings.

### P2 — Thresholds and regime changes need one registry

Capacity, promotion, confidence, risk, deadline, quality, and budget thresholds are implemented in different owners. A read-only threshold registry should expose owner, version, metric, boundary semantics, source, affected transition, fail-open/fail-closed behavior, current distance, and last crossing. It must project existing authority rather than become a new source of authority.

Implemented follow-through: `company_threshold_registry.v1` projects nine existing owner families without owning or changing any threshold: concurrency, daily budget, eval promotion, router confidence, HITL risk, task deadlines, human-review SLA, provider quota, and quality ratchets. The supervised `company_resilience_threshold_reconciler` uses one comparator-aware append seam, including correct lower-is-better quality semantics. `company_threshold_crossing_history.v1` retrieves every stored event without overlap, while a separate per-key/version projection prevents the registry's last crossing from being truncated by the 200-event summary window. The contract explicitly says capture is sampled and may miss a between-tick excursion; complete capture still requires owner-event cursors or equivalent non-blocking hooks.

### P2 — The trophic chain needs resource lineage

Task/run/receipt provenance is much stronger than resource-flow attribution. Add an analytical lineage from forcing → work → agent/tool/provider/human inputs → output evidence → memory/skill/policy reuse. This would make bottlenecks, starvation, and value conversion inspectable without changing execution rights.

Implemented follow-through: the aggregate chain remains, and a supervised reconciler now discovers terminal workflow-frame outputs and appends `company_output_resource_value_attribution.v1` lines from exact run-bound agent/provider/model/time, captured skill and memory context, tool-result checkpoints, spend, human-review effort, provider quota, and blob artifacts. Value events are linked only when their source/evidence metadata names the exact output reference. Source ledgers stay authoritative and reconciliation is idempotent.

## Strengths to preserve

- **Authority and advice are separated.** Selection, dynamics, retrieval, graphs, and evals do not grant execution authority.
- **Capacity is enforced transactionally.** Canonical slot writers share task-first/policy-row locking instead of relying on eventually consistent dashboard counts.
- **Failure remains evidence.** Runs, receipts, replay streams, drift checks, and recovery records keep perturbations diagnosable across process loss.
- **Quality has a stable reference.** The monotonic high-water mark prevents a sequence of locally acceptable regressions from becoming a downward attractor.
- **Phase changes are gated.** Policy, skill, workflow, model, and extension promotions already separate proposal, verification, and activation.

## Evidence anchors

- `docs/company-os/world-model-and-intelligence.md`
- `docs/company-os/intelligence-layer-dri-alignment.md`
- `src/company_os/company_resilience.rs`
- `src/company_os/company_resilience/attractor.rs`
- `src/company_os/company_resilience/detector.rs`
- `src/company_os/company_resilience/definitions.rs`
- `src/company_os/company_resilience/durable.rs`
- `src/company_os/company_resilience/records.rs`
- `src/company_os/company_resilience/commands.rs`
- `src/company_os/company_resilience/thresholds.rs`
- `src/company_os/company_resilience/threshold_semantics.rs`
- `migrations/20260823030000__company_operating_definitions_and_resilience_episodes.sql`
- `migrations/20260823031000__resilience_evidence_control_and_output_lineage.sql`
- `migrations/20260823033000__bounded_resilience_response_policies.sql`
- `migrations/20260824010000__automatic_attractor_dynamics.sql`
- `migrations/20260824020000__governed_overshoot_detector_policies.sql`
- `src/company_os/flywheel_dynamics.rs`
- `src/company_os/company_capacity.rs`
- `src/company_os/agent_runs/feedback_learning.rs`
- `src/company_os/replanner.rs`
- `src/company_os/quality_ratchet.rs`
- `src/company_os/runtime_policy_activation.rs`
- `src/company_os/worker_supervisor.rs`
- `src/company_os/provider_recovery.rs`
- `src/company_os/company_resilience/producers/output_lineage.rs`
- `src/company_os/production_readiness.rs`
- `web/company-console/architecture/graph.ts`

This review is architectural documentation. It does not activate policy, change admission, mutate live company data, or claim that advisory dynamics metrics are autonomous controls.
