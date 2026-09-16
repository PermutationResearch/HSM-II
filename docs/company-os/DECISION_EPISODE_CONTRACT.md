# First-class decision episodes

Status: foundational domain interface, versioned document contract, in-memory
and Postgres repositories, authenticated HTTP command/read adapter, durable
outcome-evidence request materialization, authoritative action binding,
qualified-learning consumption, and Decision Story read model implemented;
recurring scheduler and operator UI adapters are not yet wired.

## Product thesis

Company OS should distinguish the unit that executes, the unit that learns, and
the unit that creates measurable value:

- an **agent** is an execution participant;
- a **decision episode** is the learning unit;
- a **realized outcome, net of cost and risk**, is the economic unit; and
- an improving **policy** is the compounding institutional asset.

A task can contain many decisions, and one decision can coordinate many tasks.
Neither a completed agent run nor a closed task proves that a decision was good.

## What a decision episode is

A decision episode is a replayable, company-scoped account of one consequential
choice under uncertainty. It binds:

```text
question + objective + owner
→ sealed alternatives
→ policy and context identity
→ predeclared outcome measures and horizon
→ recommendation and evidence
→ human intervention and missing context
→ authorized resolution
→ separately governed execution
→ observed outcome and comparison quality
→ inert learning proposal
→ existing verification and promotion gates
```

The episode explains a choice. It never grants execution authority, settles an
external effect, or activates a policy or skill.

An inert learning proposal may become the source of a separately governed
[Improvement Episode](./IMPROVEMENT_EPISODE_CONTRACT.md). The Decision Episode
does not record evaluation, promotion, or successor inheritance itself.

## Canonical interface

The transport-independent module is
`company_os_core::decision_episode`. Its small interface is the test seam for
every adapter:

| Method | Contract |
| --- | --- |
| `DecisionEpisode::open` | Validates stable identity, ownership, a real choice set, policy/context digests, predeclared outcome measures, and a future outcome horizon. |
| `DecisionEpisode::handle` | Validates one command and emits one typed event plus the resulting state. |
| `DecisionEpisode::replay` | Rebuilds stored events through the same rules as live commands and fails closed on an impossible sequence. |
| `DecisionEpisode::snapshot` | Returns the derived read model. `has_execution_authority` is always false. |
| `DecisionEpisodeDocumentV1::try_new` | Produces the versioned transport/persistence document only when the whole event stream replays successfully. |

The wire schema is
[`schemas/company_os_decision_episode.v1.json`](../../schemas/company_os_decision_episode.v1.json).

Adapters must use this interface rather than reimplementing transition rules in
an HTTP handler, database trigger, desktop client, or model prompt.

## Events and invariants

### `recommendation_recorded`

- The selected option must be one of the sealed alternatives.
- Confidence is finite and lies in `[0, 1]`.
- Rationale and evidence references are required.
- A recommendation changes neither resolution nor execution authority.

### `human_intervention_recorded`

- Intervention kinds are `confirm`, `override`, `modify`, `defer`, and `reject`.
- Structured reasons distinguish missing context, changed constraints, risk or
  value judgment, policy exception, model error, and other explanations.
- An intervention always requires a human-readable rationale and at least one
  reason code.
- Missing context is recorded only when that is what happened. Company OS must
  not mislabel a legitimate value judgment or policy exception as missing data.

### `decision_resolved`

- The chosen option must be one of the sealed alternatives.
- A human or hybrid resolution requires a recorded intervention tied to that
  option.
- An automated resolution must match the recorded recommendation. A changed
  machine choice requires a new recommendation event rather than hidden drift.
- `authority_ref` identifies external approval or policy evidence. It is not an
  executable capability and must be independently verified by the governed
  action path.
- One episode has one resolution. A materially changed question, choice set, or
  policy opens a superseding episode rather than rewriting history.

### `outcome_observed`

- An outcome cannot be attached before resolution.
- Mature outcomes cannot predate the declared outcome horizon.
- Observations require measures and evidence references.
- Known values carry units and provenance. Unknown values carry a typed reason;
  absence is never converted to zero.
- Comparison quality is explicit: `not_established`, `baseline`, or
  `experiment`. A temporal association is not silently presented as causal
  uplift.

### `learning_proposed`

- A learning proposal requires at least one mature outcome.
- It names the target policy, hypothesis, proposed change, and evidence.
- Its activation status is always `proposed` inside this module.
- Activation remains owned by existing verifier, evaluation, review, promotion,
  rollout, and rollback modules.

## Relationship to existing Company OS ledgers

Decision episodes connect existing records; they do not replace their authority.

| Existing record | Relationship |
| --- | --- |
| Tasks, goals, and DRIs | The episode links to the work, objective, and accountable outcome owner. |
| Prompt receipts and context manifests | Supply reconstructable context identity and evidence references. |
| HITL override events | May be adapted into a decision intervention when the override concerns the same business choice. Generic pause/proceed preference learning remains separate. |
| Approval requests and governance events | Supply authority evidence for resolution; the episode does not approve itself. |
| Command and action ledgers | Execute and settle effects after independent admission. A resolved choice is not proof of execution. |
| Terminal receipts, Workflow Economics, and customer-value events | Supply outcome evidence without treating task completion as economic value. |
| Trace router and flywheel selection decisions | Remain bounded specialist decision records. They may export into this contract when a product surface needs a unified story. |
| Eval, trace-to-skill, and runtime-policy promotion | Verify and dispose learning proposals. The episode only proposes. |

## Adapter design

Adapters are being added in this order.

### 1. Postgres adapter

Use an immutable episode registry plus an append-only event stream:

```text
company_decision_episodes
  id, company_id, decision_key, task_id, goal_id, dri_ref,
  document_schema, open_document, open_digest, outcome_horizon_at,
  opened_at, recorded_at

company_decision_episode_events
  company_id, episode_id, sequence, event_kind, event_document,
  previous_event_hash, event_hash, recorded_at
```

Required properties:

- tenant-bound composite foreign keys and RLS;
- one idempotent `decision_key` per company;
- server-assigned contiguous sequence under a row lock;
- hash-chained canonical JSON documents;
- append-only runtime permissions;
- no direct update or delete; a future governed company-erasure path must make
  any exceptional deletion explicit and auditable;
- load returns the versioned document and calls `DecisionEpisode::replay`;
- persistence failure cannot leave an in-memory state presented as committed.

This seam is implemented by `DecisionEpisodeRepository`,
`InMemoryDecisionEpisodeRepository`, and
`PostgresDecisionEpisodeRepository`. Both implementations return the same
versioned document, derived snapshot, and verified stream head. Competing
Postgres appends serialize on the immutable root row; loads verify the open
digest, every sequence and hash link, and then call `DecisionEpisode::replay`.
The domain state machine does not depend on either adapter.

### 2. Company OS command adapter

Recommended operator interface:

```text
POST /api/company/companies/{company_id}/decision-episodes
POST /api/company/companies/{company_id}/decision-episodes/{episode_id}/commands
GET  /api/company/companies/{company_id}/decision-episodes/{episode_id}
GET  /api/company/companies/{company_id}/decision-episodes
```

The command endpoint accepts the tagged `DecisionCommand` shape. The server
loads and replays the stream, handles one command, appends one event under a
required request idempotency key, and returns the resulting snapshot. HTTP is
an adapter, not a second implementation of the state machine.

The implementation uses task-scoped principal admission. Authority
revalidation, request idempotency, repository mutation, and the authored
governance receipt share one transaction. Domain refusals commit a structured
`decision_episode_command_refused` receipt without appending a decision event.
Human intervention and human/hybrid resolution actor fields must match the
authenticated principal. Reads require an active company-agent principal.

### 3. Outcome observation adapter

At the declared horizon, create an operator-visible request for evidence rather
than manufacturing an outcome. Connectors may propose observations, but an
authoritative external source, deterministic verifier, or accountable operator
must supply provenance. Late-arriving evidence appends a new observation; it
does not rewrite what was known earlier.

The implemented adapter adds an immutable
`company_decision_outcome_requests` record only after an episode is resolved
and its declared horizon has arrived. Materialization is tenant-scoped,
bounded, and idempotent; mature and censored outcomes are terminal for new
request creation, while preliminary and unknown observations remain visible as
incomplete evidence. Request status is always derived from the append-only
outcome stream rather than updated in place.

```text
POST /api/company/companies/{company_id}/decision-episodes/outcome-requests
GET  /api/company/companies/{company_id}/decision-episodes/outcome-requests
POST /api/company/companies/{company_id}/decision-episodes/{episode_id}/outcomes
```

The mutation routes use task-scoped authority revalidation, request
idempotency, and governance receipts in the same transaction as the request or
outcome event. Both the dedicated outcome route and the general decision
command route reject observations dated beyond the server clock, so a caller
cannot reach a future horizon by supplying a future `as_of` value.
Automatic periodic invocation is intentionally still a scheduler integration
task; the adapter itself never fabricates an observation.

### 4. Action-binding adapter

Before learning routing, the implemented action-binding adapter connects a
resolved decision to execution facts owned elsewhere:

```text
POST /api/company/companies/{company_id}/decision-episodes/{episode_id}/executions
POST /api/company/companies/{company_id}/decision-episodes/{episode_id}/settlements
```

An execution request names only an existing `command_execution` or
`tool_execution` identity. The server reads the tenant-bound canonical receipt
or replays the immutable tool-execution stream, snapshots its exact status,
event/version identity, and digest, and appends
`company_decision_execution_bindings`. The endpoint never dispatches the
execution and always receipts `execution_authority_created: false`.

A settlement request names an existing decision execution binding; it cannot
submit a disposition. Only a later replay-verified tool event whose
`flow.governed_effect.state` is `committed`, `failed`, or
`reconcile_required` can append `company_decision_settlement_bindings`.
`reconcile_required` projects as `unknown`. A succeeded command receipt proves
that the command runner returned successfully, but by itself remains
insufficient proof of external settlement.

Both ledgers are append-only and tenant-scoped. Authority revalidation, source
verification, binding insertion, request idempotency, and governance receipt
share one transaction. Direct database inserts are trigger-checked against the
resolved episode and exact canonical source document, so a transport bypass
cannot manufacture a link or disposition.

### 5. Learning adapter

Translate an inert proposal into the appropriate existing lane:

- context or ontology gap → governed memory/knowledge proposal;
- procedural gap → trace-to-skill proposal;
- routing or runtime gap → runtime-policy delta;
- business-policy gap → reviewed policy proposal with a declared evaluation;
- insufficient causal evidence → experiment or comparison-design task.

No generic `activate_learning` command belongs in the decision-episode
interface.

The [Override Researcher](./OVERRIDE_RESEARCHER_CONTRACT.md) is a read-only
upstream aid for this adapter. It can group repeated, enacted human overrides
with mature outcome evidence into inert proposal drafts, but it cannot evaluate,
promote, activate, or claim causal benefit for a policy delta.

The implemented consumer is deliberately narrower than activation. It reads
only Improvement Episodes with a passing independently attested evaluation, a
canonical promoted snapshot with an independent verifier, and an exact matching
observed-successor cycle:

```text
GET /api/company/companies/{company_id}/decision-learnings/qualified
```

`POST .../decision-episodes/{episode_id}/commands` accepts an optional
`learning_influence_episode_ids` list only for `record_recommendation`. The
recommendation and all influence rows commit atomically. If any named episode
is not qualified, the savepoint rolls back the recommendation while the outer
transaction commits request idempotency and a reason-coded
`decision_learning_influence_refused` receipt.

Each influence seals the exact recommendation sequence, Improvement Episode,
source decision and proposal, copied policy delta, source learning-document
digest, evaluation/promotion/successor binding IDs and digests, promoted skill,
actor, and timestamp. Decision and Decision Story reads expose those influence
records. Attribution grants no policy, resolution, promotion, or execution
authority.

## Product surface

The primary read model should be a **Decision Story**, not an agent transcript:

1. What choice was being made?
2. What options and constraints were considered?
3. What did the system recommend, with what confidence and evidence?
4. What did a human change, and why?
5. Who was authorized to resolve it?
6. What action was separately executed and settled?
7. What outcome matured, and how strong is the comparison?
8. What learning is proposed, verified, promoted, rejected, or still unknown?

Agent and model identity remain inspectable provenance, not the top-level unit
of product navigation.

The implemented `DecisionStoryV1` projection is available at:

```text
GET /api/company/companies/{company_id}/decision-episodes/{episode_id}/story
```

It exposes the sealed question, alternatives, recommendation history, human
interventions, resolution, outcome observations, evidence-request state, and
inert learning proposals. Execution is `not_linked` or `linked` with canonical
source identities and digests. Settlement is `not_linked`, `committed`,
`failed`, or `unknown`, with the exact tool event/version and evidence digest.
The projection always reports `has_execution_authority: false`.

## Measures

Decision-system reporting should add measures that cannot be reduced to agent
activity:

- outcome maturity and unknown/censoring rate;
- decision latency and time to evidence;
- intervention rate by structured reason;
- missing-context recurrence;
- recommendation calibration;
- resolution-to-execution and execution-to-settlement gaps;
- realized value and cost per mature episode;
- policy uplift against a frozen baseline or experiment;
- learning proposal acceptance, rejection, rollback, and repeated-effect rate.

Do not report regret, causal lift, or economic value when the comparison contract
does not support it.

## Current evidence boundary

The core module, schema, repositories, authenticated HTTP routes, durable
outcome requests, action-binding ledgers, and Decision Story projection
establish the shared vocabulary and executable adapter boundary. They prove a
decision can reference canonical execution and governed settlement evidence;
they do not prove automatic outcome capture, customer economic value, causal
uplift, or improvement of a business policy. Those claims require the remaining
scheduler, learning-routing, operator-surface, and workflow-specific pilot
evidence described above.
