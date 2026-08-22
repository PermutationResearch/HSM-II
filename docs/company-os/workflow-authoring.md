# Workflow Authoring Contract

Company OS workflows have one declarative authoring path and one execution
authority. Authors write a repository-owned source document. The strict
compiler turns it into a versioned definition artifact, and the Phase-2
company catalog stores immutable tenant-scoped versions. The definition does
not execute itself and does not create a second scheduler or ledger.

Program pointer: Beads epic `hsm-80yk` (workflow authoring and unified run
story). Definition/compiler work is tracked by `hsm-80yk.1`; persistence and
recipes by `hsm-80yk.2`.

## Canonical Source

A workflow source lives at:

```text
.hsm/workflows/<slug>.workflow.md
```

The file has two parts:

1. YAML frontmatter for definition metadata.
2. Exactly one fenced `hsm-workflow` block containing a strict XML/JSX-like
   node tree.

For example:

````markdown
---
name: Implement a reviewed change
version: 1
description: Implement, independently review, and approve a change.
driPolicy: owning-dri
capabilities: [code, review]
budgets:
  maxTokens: 12000
  maxSpendMicros: 500000
  maxDurationSeconds: 1800
  maxParallelism: 4
---

```hsm-workflow
<Sequence id="implement-reviewed-change">
  <Task id="implement" profile="auto" output="implementation" />
  <Loop id="review-loop" maxIterations="3" until="review.approved">
    <Task id="validate" profile="standard" output="validation" />
    <Review id="review" profile="reviewer" independent="true" />
    <Task id="repair" profile="auto" when="!review.approved" />
  </Loop>
  <Approval id="ship-gate" authority="dri" when="risk.consequential" />
</Sequence>
```
````

The Phase-1 compiler implements the contract below. The canonical
machine-readable contract lives at
[schemas/company_os_workflow_definition.v2.json](../../schemas/company_os_workflow_definition.v2.json).
That schema is authoritative if this summary drifts.

`<slug>` comes from the source filename; it is not a frontmatter field.
Frontmatter `version` is the positive integer revision of that authored
workflow. It is independent of the output schema generation: a workflow with
`version: 7` still compiles to `hsm.company_os.workflow_definition.v2`.

### Frontmatter reference

| Field | Type | Required | Initial Phase-1 rule |
| --- | --- | --- | --- |
| `name` | string | yes | Human-readable definition name. |
| `version` | positive integer | yes | Authored workflow revision; not the schema's `v2`. |
| `description` | string | no | Human-readable description. |
| `tags` | array of strings | no | Catalog/classification labels. |
| `inputs` | map of string keys to string type descriptors | no | Declared input interface; descriptors remain data. |
| `outputs` | map of string keys to string type descriptors | no | Declared output interface; descriptors remain data. |
| `driPolicy` | string | no | Declared DRI-selection policy; inert until runtime lowering enforces it. |
| `capabilities` | inline array of strings | no | Provider-neutral capability requirements. |
| `budgets` | indented map of positive integers | no | `maxTokens`, `maxSpendMicros`, `maxDurationSeconds`, and `maxParallelism` (at most 64). |

Unknown frontmatter fields are rejected by the initial contract.
List entries are non-empty, trimmed, comma-free literals and lists contain at
most 1,024 entries. Input and output map keys are trimmed and colon-free so a
validated JSON definition always has an unambiguous source representation.

### Node reference

Every node requires a quoted string `id` of at most 128 characters and may
have a quoted string `label`. Other strings are limited to 4,096 characters.

| Node | Additional attributes | Children / nesting | Compile-time bound or rule |
| --- | --- | --- | --- |
| `Sequence` | none | one or more child nodes | Children retain source order. |
| `Task` | optional execution-policy attributes below | leaf | Declares one future canonical work unit. |
| `Parallel` | `maxConcurrency`: required unsigned integer | one or more child nodes | `1..=64`; declaration only until Phase 5. |
| `Loop` | `maxIterations`: required unsigned integer; `until`: required inert string predicate | one or more ordered child nodes | `maxIterations` is `1..=10000`; the compiler does not evaluate `until`. |
| `Approval` | `authority`: required string; optional inert `when` | leaf | Declares the authority requirement and condition; grants no approval. |
| `Review` | `independent`: required boolean literal `true`; optional execution-policy attributes below | leaf | Declares independent review; distinct runtime identity is not established at compile time. |
| `Wait` | `predicate`: required inert string predicate | leaf | The compiler does not poll or evaluate the predicate. |

Task and Review accept the same provider-neutral execution declarations:
`profile`, `output`, `when`, comma-delimited `capabilities`, comma-delimited
`tools`, `sandbox`, `egress`, positive `contextBudgetTokens`, positive
`tokenBudget`, comma-delimited `adapterClasses`, and `fallback`. The JSON IR
stores them in a typed `executionPolicy` object. Provider, vendor, model, and
harness attributes are not part of this language and are rejected.

The parser rejects unknown tags, unknown or duplicate
attributes, unquoted attributes, braces/code/text inside the tree, mismatched
tags, multiple roots, empty containers, duplicate IDs, and malformed or
out-of-range values. It also caps source at 256 KiB, nesting depth at 32, and
the tree at 1,024 nodes. Inert strings reject braces, angle brackets, quotes,
and line breaks. Source compilation and validated JSON deserialization both
preserve the bounded, private IR invariants and formatter round-trip.

## Compile-Time Contract

Phase 1 accepts only these primitives:

- `Sequence`: ordered child nodes.
- `Task`: declares one future canonical Company OS unit of work.
- `Parallel`: branches with a declared finite concurrency bound.
- `Loop`: repeated structure with a declared finite iteration bound and inert
  stop predicate.
- `Approval`: a declared future human approval point.
- `Review`: a declared future independent review unit.
- `Wait`: a declared future wait or signal point.

The strict compiler validates syntax, literal types, required attributes,
IDs, nesting, and finite bounds and emits deterministic canonical JSON and
a content hash. It does not prove that a reviewer has a distinct identity,
enforce concurrency, count iterations, evaluate predicates, wait durably, or
grant approval. Adding a primitive is a versioned language and schema change,
not an invitation to interpret arbitrary tags.

## Compiler Output

Under the Phase-1 contract, successful compilation emits the canonical
intermediate representation:

```text
hsm.company_os.workflow_definition.v2
```

The v2 artifact is deterministic and suitable for content hashing,
immutable versioning, validation, catalog display, and later lowering. It
describes intent and structure only. Compilation grants no execution authority
and has no side effects.

The authoring preview is read-only. It may show the validated tree,
diagnostics, and declared bounds, but it cannot start, resume, approve, signal,
or mutate a workflow or Company OS task.

## Deliberately Non-Executable

Workflow source is not MDX and is not an application component. It permits no:

- executable MDX or embedded JavaScript;
- imports, modules, or package resolution;
- callbacks, expressions, or dynamic evaluation;
- React components, hooks, or rendering side effects.

Markdown prose outside the fenced block is documentation only. Under the
Phase-1 contract, the compiler must not execute it. This literal/no-code
restriction is a compile-time safety boundary: workflow source cannot invoke
an MDX or JavaScript runtime through this format. It does not by itself make an
unfinished or unbounded parser safe for arbitrary untrusted bytes; the parser
limits above and their adversarial tests are also required.

## Versioned Company Catalog

The Phase-2 registry separates a stable company-local identity from immutable
authored versions:

- `company_workflow_definitions` owns the company and slug. Its only lifecycle
  transition is active to archived; identities are never deleted or renamed.
- `company_workflow_definition_versions` binds the exact authored source,
  source hash, canonical v2 IR, definition hash, author/provenance, version,
  and optional same-definition predecessor. Rows are append-only.
- `company_workflow_definition_promotion_events` is append-only readiness
  evidence. A database-assigned per-version sequence makes projection
  deterministic and enforces `draft -> candidate -> promoted | deprecated`
  and `promoted -> deprecated` even for concurrent writers.

The company-scoped API provides:

- `POST .../workflow-definitions/validate` for read-only compiler diagnostics;
- `POST .../workflow-definitions/import` for idempotent immutable import;
- `GET .../workflow-definitions` and `GET .../workflow-definitions/{id}` for
  catalog and version history;
- `GET .../versions/{version}` and
  `GET .../versions/{left}/diff/{right}` for exact content and structural diff;
- governed archive and promotion-event writes; and
- `POST .../versions/{version_id}/tasks/{task_id}` to link one exact version to
  a canonical task.

Writes require verified Company OS mutation admission and tenant context.
Importing the same definition hash is idempotent under concurrency. A task may
link at most one immutable version of a given workflow definition; linking an
archived identity is refused, while an already-linked archived version remains
resolvable for audit and reproducibility.

The task capability reference carries the definition ID, version ID, authored
version number, slug, content hash, and required flag. Native run admission
resolves that identity against the immutable company catalog while holding the
task admission lock, then freezes the exact references into the signed/digested
execution envelope. Any task/catalog mismatch refuses the run before the
`execution_start` receipt. Public run projection exposes the frozen references
as redacted envelope evidence without revealing prompt contents.

The initial repository recipes live under `.hsm/workflows/`, with companion
agent-facing skills under `skills/workflow-*/` and eval fixtures under
`.hsm/evals/`. Repository availability is not promotion evidence: a company
must import a version, link it to a task, and advance readiness through the
append-only promotion ledger.

## One Ledger and Execution Path

Postgres Company OS remains the sole ledger and authority for workflow
execution. The Phase-3 sequential baseline lowers v2 nodes into canonical
Company OS tasks and runs, using the existing tenancy, DRI, admission,
governance, budgets, evidence, settlement, wait, and terminal-outcome paths.
The workflow definition is neither a shadow task database nor a second engine.

The retired root workflow-combinator module stays retired. No authoring,
compiler, or preview work may restore it or route around the canonical Company
OS runtime.

The existing `hsm.company_os.dynamic_workflow.v1` / `workflow_plan` artifact is
a flat planning representation accepted as a compatibility input. Its strict
converter preserves ordered steps as a conservative `Sequence` of `Task`
nodes, maps supported DRI and budgets, and refuses invalid definitions without
inferring stronger orchestration semantics. v1 is not a competing authoring
language or execution engine. See
[Native Dynamic Workflows](native-dynamic-workflows.md).

## Sequential Frame Baseline

Phase 3 adds a durable node-attempt checkpoint over the existing task/run
ledger. `company_workflow_frames` is not a scheduler or an event source:
`run_execution_events` remains authoritative, and every workflow lifecycle and
sensor event carries the exact definition-version, node, frame, and attempt
identity.

The governed runtime surface is intentionally narrow:

- `GET .../agent-runs/{run_id}/workflow-frames` projects the durable attempts;
- `POST .../agent-runs/{run_id}/workflow-frames/admit-next` recompiles and
  verifies the exact immutable source, derives the next deterministic node,
  and either resumes the current attempt or admits the truthful next attempt.
  Once all frames settle, it returns an explicit `terminal_handoff` naming the
  canonical execution lane as the only legal root-run settlement owner;
- `POST .../workflow-approvals/{approval_id}/decision` records an authenticated
  approval decision after enforcing the authored authority and a distinct
  requester/decider identity.

There is no public raw frame-transition route. Task and Review nodes materialize
canonical child tasks and park the root run on the existing deferred-wait lane,
which releases worker capacity. Successful reconciliation requires the child
task and child run to have completed through canonical settlement. Producer and
reviewer identities are rebound to the canonical child-run executor, and a
review whose executor differs from its independently bound reviewer is refused.
Child-run spend is projected into frame executor evidence from `spend_events`;
it is not copied into a second spend ledger.

Approval nodes use `company_approval_requests` and the existing human-approval
wait predicate. Wait nodes lower only to the existing bounded predicates using
one of these authored literal forms:

- `workspace_artifact:<workspace-relative-path>`;
- `task_reaches_state:<task-uuid>:<state,...>`;
- `human_approval:<decision-kind>`.

Every wait requires a deadline of 1 second through 7 days. Unknown predicate
forms, including Phase-6 `signal.*` names, fail closed. A satisfied condition
resumes exactly once through the wait poller; an expired condition fails its
linked frame before the canonical root run becomes terminal.

Sequence order, Task, Review, Approval, and Wait are the Phase-3 baseline.
Parallel and Loop remain explicit refusals until Phase 5 supplies bounded
fan-out/join, iteration, cancellation, and budget semantics. Final root-task
settlement remains owned by the canonical execution lane, including linked
external-close evidence; frame completion never bypasses that lane.

The Phase-3 restart proof uses a clearly named “implement-reviewed sequential
baseline”: Task → independent Review → DRI Approval → Wait. It recreates the
service state between control calls and proves that active frames resume rather
than duplicate. The repository's looped `implement-reviewed` recipe is not
silently treated as Phase-3 evidence; its `Loop` becomes executable only in
Phase 5.

## Unified Run Story and Bounded Composition

Phase 4 exposes one bounded, server-authoritative run story at
`GET .../agent-runs/{run_id}/story`. It joins canonical run/task state, the
definition, node tree, frames, execution events, spend, approvals, waits,
snapshots, rewind points, forks, artifacts, blockers, conclusions, and legal
actions under one PostgreSQL statement/MVCC snapshot. The Console consumes this
projection rather than reconstructing terminality or authority from client-side
metadata conventions.

Phase 5 makes `Parallel` and `Loop` actionable containers without adding a
scheduler. Parallel children are canonical tasks/runs with isolated workspace
identity and capacity bounded by both authored `maxConcurrency` and workflow
`maxParallelism`. Loop children carry exact iteration identity and use the
closed stop-condition vocabulary. Joins are deterministic, cancellation and
budget hard stops drain active children, and an unresolved required child can
never produce parent success.

## Frame Operations (Phase 6 in progress)

Frame operations are read-first and lineage-only:

- `GET .../workflow-frames/timeline` returns frame order plus exact checkpoint
  and available fork lineage;
- `GET .../workflow-frames/diff` compares structured frame/output state and,
  when both frames have broker evidence, the governed workspace content
  digests;
- `POST .../workflow-frames/{frame_id}/checkpoint` binds one terminal frame to
  an exact broker rewind point and/or Company OS snapshot artifact. The binding
  copies definition/input/output digests, is tenant/run checked, append-only,
  idempotent for the same evidence, and emits a governance receipt;
- `GET .../workflow-frames/{frame_id}/operations/preview?operation=...` shows
  restored, retained, and successor-invalidated state. It plans from the same
  encrypted tool-cycle journal used by crash recovery and classifies each
  action as `reusable`, `re_executable`, `reconciliation_required`, or
  `human_gated` without exposing private arguments or provider keys.
- `POST .../workflow-frames/{frame_id}/successor/prepare` now turns an allowed
  frame preview into a recoverable fork preparation: inside the authenticated
  mutation transaction it re-reads the same fork-preview invariants (terminal
  frame, immutable definition/checkpoint digests, active rewind point,
  workspace generation, and zero active leases), then rechecks the exact
  source checkpoint, creates child tasks and durable branch execution
  intents, and returns the branch-to-run handoff evidence. The response carries
  a deterministic preparation key, so a response-loss retry recovers the same
  fork/branch set instead of creating a duplicate. Each branch still
  enters the canonical VCS workspace and worker admission routes explicitly;
  preparation does not schedule work. The prepared-branch execution route now
  admits the exact child run first, then provisions (or reuses) the governed
  broker clone from the parent run's completed publication before any provider
  or tool starts. The clone ledger is therefore bound to the persisted child
  run identity rather than an in-memory candidate.
- `POST .../workflow-frames/{frame_id}/successor` accepts the resulting
  successor frame and optionally its branch id. When supplied, the handler
  proves that the branch belongs to this frame's exact immutable successor
  preparation (fork, parent run, checkpoint, preparation key, and branch
  membership) and that the frame belongs to the branch's admitted run before
  the database-owned append-only lineage function records the edge.
- `POST .../run-forks/{fork_id}/select` is the authenticated Gate boundary for
  a prepared fork. The handler revalidates the tenant/principal admission and
  delegates winner selection to the database-owned Gate function, which
  recomputes settled branch terminal/workspace evidence and spend, archives
  losers, and appends the authenticated selection receipt. Missing or
  settlement-pending branch evidence is refused; the request body cannot
  supply a score or spend amount.

Preview fails closed on definition/checkpoint digest drift, non-terminal
frames, settlement-pending runs, inactive/missing rewind evidence, workspace
generation drift, active leases, corrupt private journals, ambiguous
destructive effects, and approval transfer. A completed destructive tool result
is explicitly reusable and is never proposed for re-execution.

Mutation confirmation is still deliberately unavailable in this slice. The
preparation endpoint creates the recoverable branch generation, while prepared
branch execution performs the bounded workspace-provisioning handoff and then
uses the canonical worker/settlement path; successor frame binding remains an
explicit receipt rather than a hidden scheduler call.
`hsm-80yk.6` therefore remains open behind `hsm-run-fork-branching-exw` until
those receipts are covered end to end.

Phase 7 remains blocked by `hsm-th1.8` and the executor seam for promoted
adapter selection and a complete control façade. A surface-neutral operator
vocabulary contract is nevertheless available at
`GET /api/company/operator-vocabulary` as
`hsm.company_os.operator_vocabulary.v1` (see
[schemas/company_os_operator_vocabulary.v1.json](../../schemas/company_os_operator_vocabulary.v1.json)). It standardizes `ps`, `inspect`,
`what`, `why`, `pause`, `resume`, `signal`, `steer`, `attach`, `timeline`,
`diff`, `rewind`, `fork`, and `replay`, and labels each as read-only,
governed, preview-only, or unsupported. `pause`, `signal`, and `attach` are
explicit refusals today; recognizing their names does not imply execution
authority. The contract is vocabulary/conformance scaffolding, not a claim of
a fully harness-portable executor.

The additive selector contract is available from `company-os-api` as
`hsm.company_os.workflow_node_selector.v1`. It consumes the validated
`NodeExecutionPolicy` plus a server-owned snapshot of registered adapter
descriptors and returns the selected opaque adapter id, portable adapter class,
profile, fallback disposition, and deterministic rationale. Equal-priority
matches, unavailable profiles/classes, duplicate registry identities, and
empty identities fail closed. Frame admission records the resolution under
`executor_evidence.workflow_node_selector`; the resolution is observational
evidence and does not dispatch work or create a second executor.

The Company OS MCP server also exposes the short operator names `ps`,
`inspect`, `what`, `why`, `timeline`, `diff`, `preview`, `rewind`, `replay`,
and `steer` as thin aliases over the same server-authoritative list, run-story,
frame-operation, and governed live-steer handlers. `rewind` and `replay` are
fixed-operation read-only previews; `steer` requires the existing strict
confirmation and principal admission. They return the descriptive API payload
unchanged; the aliases are vocabulary ergonomics, not a second projection or
execution authority. Pause, signal, and attach remain explicit unsupported
dispositions in the vocabulary contract. The `company-os` CLI uses the same
stable read vocabulary and transport.
