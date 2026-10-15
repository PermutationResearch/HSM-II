# Executable Plan IR

Status: the v1 transport contract, expression evaluator, canonical digest,
replayable step-evidence contract, and `CompanyOp` materialization seam are implemented in
`crates/hsm-api-contract/src/executable_plan.rs`. The bounded scheduler,
task-event checkpoints/evidence, journaled workspace reconciliation projection,
digest-indexed child-plan registry and receipt-set hashing, governed workspace-effect executors,
append-only governance revision events, and COW shell compatibility adapter are
implemented in `src/company_os/`. A JS-like compiler frontend remains follow-on
work.

## Persistent company workbench

The RLM bridge exposes a small persistent helper library over this closed plan
runtime. `company_workbench` lists the latest named helper versions or saves a
new version; `execute_plan` can run one by `helper_name` (and optional
`helper_version`) or by its existing digest. Each helper is a
company-scoped `ExecutablePlanV1` with no task binding. Its content remains
immutable and content-addressed; changing a helper appends a version instead
of rewriting the old plan. The registration event records who saved that
version.

Helpers execute inside the current admitted RLM task. Saving is available only
to the full worker lane. A helper does not retain or broaden its creator's
permissions: workspace effects re-enter the current task's ordinary tool
authorization and receipt path. The bridge validates the complete registered
child-plan graph before execution, including company/task scope and supported
effect kinds. Nested plans therefore compose by digest while their execution
evidence remains in the existing plan/task event ledgers.

The current workbench is deliberately smaller than a persistent Lisp image:
it stores immutable bounded plans, not a mutable process namespace or arbitrary
JavaScript. Child-plan inputs must equal the child's sealed `frozenInputs`, so
helpers are reusable fixed-input recipes rather than general parameterized
functions. A source-language authoring frontend, generic input schema for
helpers, history browser, and explicit review/promotion workflow remain future
slices. The RLM agent can currently author the canonical JSON plan directly;
the plan contract, not generated source code, defines what may execute.

## Design claim

The durable product is a canonical JSON plan graph with bounded evaluation and
typed effects. A JS-like language can be a convenient compiler frontend, but it
is not the safety model and it is never the runtime IR.

```text
JS-like source / MCP / CLI / UI / Code Mode
                    |
              parse + compile
                    v
        canonical ExecutablePlanV1
       /            |              \
closed expression  CompanyOp     WorkspaceEffect
      ISA         authority seam  publication seam
```

The split is deliberate:

1. A frontend parses familiar syntax and emits a candidate plan.
2. Contract validation rejects unknown instructions, unbound names, excessive
   bounds, shell capabilities, and malformed effect declarations.
3. The expression evaluator interprets the closed ISA under explicit budgets.
4. The scheduler materializes generic call leaves into existing `CompanyOp`
   values. Existing authority grants and receipts remain authoritative.
5. Workspace leaves acquire host-owned workspace authority and publish through
   the `WorkspaceEffect`/Hashline seam.

“The source is not run” does not mean “nothing executes.” The expression ISA
has an interpreter. Its complete instruction set and resource behavior are part
of the contract below.

## Canonical plan envelope

`ExecutablePlanV1` binds:

- schema and plan identity;
- company and optional task scope;
- frozen JSON inputs and their canonical digest;
- one executable root graph;
- an explicit workspace publication promise;
- the canonical digest of the complete envelope.

Canonicalization recursively sorts object keys and preserves array order and
scalar representation. The plan digest excludes only the `planDigest` field.
A child plan is addressed by this digest, not by mutable source text or a
filesystem path.

Validation seeds the lexical environment with exactly one binding, `inputs`.
Frontends access an input field by compiling it to `get(ref("inputs"), key)`.
Bindings are immutable and cannot be redefined in the same scope.

## Expression ISA

The wire representation is a tagged JSON object with `op` equal to one of the
following instructions. Unknown fields and unknown instructions are rejected.

| Instruction | Inputs | Result | Defined failure |
|---|---|---|---|
| `literal` | JSON value | the same value | invalid static collection/depth bound |
| `ref` | binding name | immutable bound JSON value | unbound reference |
| `get` | object expression, static key | exact field value | non-object or missing key |
| `eq` | two expressions | strict JSON equality | child evaluation failure |
| `and` | 1–10 expressions | short-circuit boolean conjunction | non-boolean operand |
| `or` | 1–10 expressions | short-circuit boolean disjunction | non-boolean operand |
| `not` | one expression | boolean negation | non-boolean operand |
| `array` | 0–10 expressions | array in declaration order | collection budget exceeded |
| `object` | 0–10 static fields | object | collection budget exceeded |
| `filter` | array, binder, predicate, `maxItems` | selected prefix items | non-array or non-boolean predicate |
| `map` | array, binder, body, `maxItems` | mapped prefix items | non-array input |
| `take` | array, `maxItems` | input prefix | non-array input |

There are no dynamic calls, computed property names, setters, mutation,
prototype access, globals, exceptions, user-defined functions, implicit type
coercions, I/O, clocks, randomness, or host object references.

### No capture

`filter` and `map` evaluate their collection expression in the surrounding
scope. They evaluate each predicate/body in a fresh environment containing
only the declared binder. A body cannot capture `inputs`, a prior `let`, or an
outer collection binder. Nested collection expressions repeat the same rule.

The graph-level `for_each` node uses the same discipline: its body sees only
the item binder. Any other data must be compiled into the item value before the
loop. This makes dependencies visible in the plan instead of hiding them in a
closure.

### Bounds and deterministic truncation

Every collection operator declares `maxItems` in the range 1–10. `filter`,
`map`, `take`, and `for_each` inspect only the first `maxItems` values in input
order. A filter does not scan an unbounded array looking for ten matches.
Parallel branch arrays are also capped at ten.

The evaluator additionally enforces:

- a step budget, including collection iterations;
- a recursion-depth budget;
- a constructed-collection budget;
- a canonical output-byte budget on every intermediate value.

The current default evaluator profile is 10,000 steps, depth 64, 10 constructed
collection items, and 256 KiB per intermediate value. A host may use lower
limits. It must reject a plan whose declared bound exceeds the host profile;
silently changing a bound would change the plan’s meaning.

Errors are typed as either invalid contract fields, evaluation failures with a
stable code, or serialization failures. There is no JavaScript `undefined`:
missing keys are errors.

## Graph instructions

Each node has a unique, portable `nodeId` used for checkpoints and receipts.
The v1 graph contains:

- `sequence`: ordered nodes; bindings become available to later siblings;
- `let`: evaluate an expression and bind its immutable value;
- `call`: evaluate arguments and materialize an existing `CompanyOp`;
- `workspace_effect`: one typed workspace operation;
- `parallel`: bounded independent branches;
- `for_each`: bounded, optionally parallel application over an array prefix;
- `suspend`: a durable human-approval checkpoint;
- `child_plan`: invoke a plan by canonical digest with evaluated inputs.

Generic `call` nodes may not claim `WorkspaceMutation`; they must use a
`workspace_effect` node. Capabilities with `bash`, `sh`, `shell`, or `terminal`
segments are invalid. This prevents a generic call from becoming an ambient
filesystem authority escape hatch.

`ExecutablePlanCall::materialize_company_op` accepts already-evaluated object
arguments and declared dependencies, constructs `CompanyOpKind::Execute`, and
runs the existing `CompanyOp` validator. The executor must then use the existing
plan admission, authority-grant, execution, verification, and receipt path. The
new graph is orchestration above that seam, not a competing effect ledger.

### Ordering and replay

- Sequence order is semantic.
- Parallel branches may execute in any schedule, but their result array and
  receipt projection use declaration order, never completion order.
- `for_each` result and receipt order follows the bounded input prefix.
- Node completion is keyed by `(planDigest, inputDigest, invocationKey)`, where
  `invocationKey` is deterministically derived from the static node ID and its
  enclosing parallel-branch / `for_each` item positions. This makes two loop
  items separate durable effects while giving a resumed item the same
  materialized effect identity. Resumption may reuse only a matching successful
  receipt.
- A failed or missing receipt is not inferred from repository state.

### Step retry

A `call` leaf may declare `retry` (`maxAttempts` 1–10, `initialBackoffMs` ≤
`maxBackoffMs` ≤ 60 000, integer `backoffMultiplier` 1–10, optional
`retryable` subset of `transient | rate_limited | timeout`). The runtime
evaluates it as `company_os_core::step_policy::RetryPolicy`: the first retry
waits `initialBackoffMs`, each later one multiplies, capped at `maxBackoffMs`.
An absent `retry` serializes away, so existing plan digests do not change.

- Each attempt of a retrying leaf is its own effect. Its invocation key is
  `plan_attempt_invocation_key(occurrenceKey, attempt)` and its `CompanyOp`
  identity is derived from that key, so a retry never replays the failed
  operation's identity at the host seam.
- Only a receipt that settled as `failed`, which the adapter classifies as
  retryable through `ExecutablePlanEffectExecutor::classify_company_op_failure`,
  is retried. The default classification is `permanent`. An adapter error
  with no receipt, `reconciliation_required`, and `verification_failed` may
  mean the effect landed, and they are never retried. A started attempt with
  no settled evidence is still reconciliation-required.
- A retried attempt commits its result, its evidence, and one
  `executable_plan_step_retry_scheduled` event in one transaction. That event
  records the attempt, ceiling, failure class, backoff, and `notBefore`. It is
  the durable attempt count: a resumed run continues from the latest record
  and waits until its `notBefore`, so a crash neither resets nor double-counts
  attempts.
- The final attempt, success or give-up, settles under the occurrence key.
  The replay fold drops a failed attempt from the frontier only when a retry
  record names its exact evidence, under a policy the sealed plan declares,
  in attempt order, below the ceiling, for a declared class. Otherwise the
  failed receipt still fails the run.
- The scheduler waits between attempts while holding the run lock. This is
  why the bounds stay small. There is no spend-budget input yet.

Workspace-effect leaves do not retry. Their non-published outcomes are
refusals or reconciliation states.

### Suspension
### Suspension

At `suspend`, the executor persists a cursor containing the plan digest, input
digest, node ID, approval key, completed receipt identities, and lexical values
needed after the checkpoint. Resume authority must bind all of those facts.
When `resultBinding` is present, the validated approval result is bound there.
A prompt string is presentation data, not authority.

### Child plans

A child plan is both a value and a side-effecting invocation:

- its identity is its canonical digest;
- its immutable envelope is registered under `(companyId, planDigest)` in the
  tenant-scoped plan registry before a production executor resolves it; the
  registration row and `executable_plan_registered` governance event commit
  together, and the loaded envelope is revalidated against its stored digests;
- its input expression must evaluate to an object;
- the evaluated parent input must exactly equal the resolved child envelope's
  sealed `frozenInputs`; a parent may not reseal or mutate a child at runtime;
- it must remain in the parent company and (when declared) task scope;
- it receives a distinct execution/run identity and its own authority grants;
- the parent records the child result as a settled control artifact, including
  a canonical receipt-set derived from every child `PlanStepEvidenceV1` row in
  `task_events`; the set commits the child plan/input/task/run identity and
  each evidence event, evidence digest, occurrence key, and settled receipt
  digest;
- a result binding receives only the child’s declared output value.

The parent cannot inline mutable child source at resume time. If the child
already has a terminal checkpoint when its parent restarts, the runtime restores
that result instead of rerunning its leaves. A child with only a `running`
checkpoint is reconciliation-required rather than guessed. A child suspension
is projected to a parent suspension, and its approval is single-use and bound
to that persisted cursor. Composition is therefore hashable without pretending
child effects are pure.

## Evidence, not rationale

Every settled call or workspace-effect step must write one or more
`PlanStepEvidenceV1` rows through the authoritative task event transaction. A
row binds:

- company, task, run, plan, input, and node identity;
- the deterministic invocation key for that exact node occurrence;
- the exact `CompanyOp` or `WorkspaceEffect` identity;
- the monotonic task-event sequence;
- a tenant-scoped artifact ID and content digest;
- the settled effect receipt digest;
- the canonical digest of the evidence row itself.

Artifact kinds currently distinguish tool results, workspace receipts, file
snapshots, pull-request diffs, verification reports, and ordinary blob
artifacts. The bytes live in the existing artifact store or system of record;
the evidence row is a content-addressed reference, not a prose copy.

An effect evidence row without a settled receipt is invalid. A receipt without
retrievable artifact bytes is insufficient for artifact verification. The
executor must append evidence only after both exist; it never reconstructs success
from a model summary or a later `git status`.

`ReplayVerificationV1` is the portable linkage used by memory revisions, skill
candidates, and policy-promotion candidates. It contains canonical
`evidenceIds`, a closed replay predicate, and its own digest. The predicate ISA
is intentionally small:

- artifact bytes hash to an exact digest;
- the settled receipt has an exact digest;
- an RFC 6901 JSON pointer equals an exact JSON value;
- every predicate in a bounded `all` set succeeds.

The declared evidence IDs must exactly equal those referenced by the
predicate. There is no model-scored confidence predicate, fuzzy semantic
match, or “N graph paths” quorum. A third party can load the rows and artifacts
and reproduce the same result without calling a model.

LLMs may propose candidates or make semantic judgments that are recorded as
ordinary artifacts. They do not perform hashing, indexing, version ordering,
permission checks, or the final deterministic promotion decision.

## Governance revisions are a write path

Memory, skill, nested-plan, and policy changes follow an append-only lifecycle:

```text
candidate -> reviewed -> committed -> archived
```

Rejection is a reviewed decision followed by archival. There is no silent
delete and no background agent that rewrites the current row. Each lifecycle
event records the subject content digest, parent revision digest, actor
principal, evidence linkage, review decision, and prior event identity.
Postgres events are the source of truth; “current memory” and search indexes are
disposable projections.

Promotion authority attaches to the write: policy determines which principal
may propose, review, commit, archive, or promote a child plan into a reusable
tool. A model-authored role name is not a principal. Existing tenant identity,
RLS, scoped token, separate-verifier, and promotion-gate machinery remains the
authority seam.

Embeddings may rank committed revisions for retrieval. They never decide
lineage, conflict, retraction, validity, or promotion, and they are never
accepted as evidence of correctness.

## Workspace effects

The shared operation vocabulary is:

- `read`
- `stat`
- `write`
- anchored exact-text `patch`
- `rename`
- `delete`
- `mkdir`
- explicit metadata changes

Every operation has a deterministic write set. `rename` declares source and
destination. Read-only operations declare no writes. Mutation preconditions
carry the expected file digest where stale publication would be unsafe.

The plan contains only the transport-neutral operation. At execution, the host
binds it to workspace identity, company/task/run/actor identity, declared write
set, lease/fence, and request digest. Publication returns pre/post proof,
lease evidence, publish/refusal/reconciliation status, and a durable receipt
identity. The plan cannot mint this authority for itself.

Per-file publication is atomic at the workspace-effect seam. A plan containing
multiple workspace leaves must state one of:

- `explicitly_partial`: successful earlier publications remain visible when a
  later node fails. Its terminal task-event record carries this publication
  mode and the completed invocation frontier; the linked ordered step-result
  and evidence receipts establish which effects settled before the failure.
- `journaled { journalKey }`: the executor durably journals intent, each
  publication, and reconciliation state under that key. “Journaled” means
  resumable and reconcilable; it does not claim an impossible cross-filesystem
  atomic commit.

For the current scheduler, `journaled` is a hash-chained
`executable_plan_workspace_journal` stream in `task_events`. Its identity is
the company/task/plan/input scope plus `journalKey`, not a transient process or
run ID. It records one intent, every settled workspace receipt with its
step-evidence and task-result event IDs, each suspension checkpoint, and one
terminal disposition. A later run cannot reopen that named journal as fresh
work. If a failed plan has already published one or more declared writes, its
journal terminal is `reconciliation_required`; the runtime does not claim a
rollback or global atomicity. The plan terminal event exposes the deterministic
`workspaceJournalId` for direct journal lookup.

No execution path may label a multi-file result atomic merely because the
operations happened inside one process or shell command.

The current `set_metadata` executor is deliberately narrower than the wire
vocabulary: it accepts an expected content digest and changes Unix metadata on
one regular file through a held descriptor. Directory metadata is refused until
it has a descriptor-safe directory executor. This is an explicit capability
gap, not a path-level `chmod` masquerading as a governed publication.

## Shell compatibility, outside the IR

Bash is not a plan instruction. The only supported shell roles are:

1. read-only repository exploration;
2. a COW staging adapter for familiar `sed`/`awk` workflows;
3. static compatibility analysis or command preflight.

A COW adapter runs without authority to publish into the real workspace. It
uses an isolated staged clone, validates the source/staging tree, and lowers a
bounded before/after tree diff into proposed typed `WorkspaceEffect` operations
with fresh digests. It does **not** observe syscalls and does **not** claim that
the diff is a kernel-level write-set proof. Publication still occurs through the
normal workspace-effect executor. A before/after Git snapshot is not a
write-set oracle and is not sufficient authority evidence.

Static preflight may reject known-dangerous commands or identify unsupported
constructs. It cannot prove the write set of arbitrary shell code, so it never
upgrades a shell process into a trusted plan node.

## Implemented runtime slices and remaining work

The current runtime slices are deliberately narrow and explicit:

1. `executable_plan_runtime.rs` evaluates bindings, materializes `CompanyOp`
   leaves, executes typed workspace leaves, persists step result/evidence rows,
   checkpoints every settled node, and resumes only from the latest suspended
   persisted cursor. It folds validated checkpoint history to recover settled
   fan-out occurrences, restores checkpointed result bindings, and derives a
   stable identity per parallel/`for_each` occurrence. When concurrent siblings
   settle alongside a failure or suspension, it folds every settled sibling
   frontier before recording the parent outcome. A runtime contract failure
   after admission also writes a failed terminal checkpoint before returning
   the contract error to the caller. For `journaled` publication, the scheduler
   atomically commits each workspace result/evidence link, journal entry, and
   checkpoint in one task-event transaction; the terminal journal computes
   whether partial publication requires reconciliation. A successfully settled
   child plan produces a canonical receipt set from its task-event evidence;
   the parent commits that set and its digest as the child control artifact.
   Results retain declaration order and are bounded by the plan contract.
2. `execution_log.rs` stores checkpoint envelopes, step results, evidence,
   suspension markers, and terminal markers in append-only `task_events`.
   Step-result and checkpoint payloads both carry task/run/plan/input identity,
   and checkpoint digests are verified before use.
3. `workspace_effect.rs` executes `read`, `stat`, `write`, anchored `patch`,
   `mkdir`, `rename`, `delete`, and fenced regular-file Unix metadata through
   containment, revision, lease, and receipt seams. Directory metadata remains
   explicitly refused. Before any effect re-enters a publisher, the executor
   loads the one matching durable governance receipt by its sealed effect
   identity and verifies its request/authority/digest binding. This lets a
   scheduler retry finish a missing `task_events` evidence/checkpoint commit
   after a file publication, rather than replaying the write against changed
   state. The governance ledger enforces one receipt identity per effect.
   Missing receipts permit the first publication; malformed or
   ambiguous receipt history is reconciliation-required. A failed receipt
   projection after publication is also reconciliation-required. Task-scoped
   refusals are persisted as both a system-origin governance receipt and
   `task_events.dispatch_refused`; failure to append that receipt never
   changes the refusal result.
4. `governance_revisions.rs` appends candidate → reviewed → committed →
   archived events with content/parent digests, distinct principals, evidence
   linkage, and deterministic replay verification.
5. `cow_shell_adapter.rs` is compatibility infrastructure only: static
   preflight, isolated staged execution, and proposed typed effects. It rejects
   symlink/special-file trees and directory-metadata deltas, and it never
   publishes directly to the governed workspace.

The remaining slices are:

1. Projections for committed memory, skill, and policy revisions, reusing the
   existing promotion gates.
2. A JS-like parser/compiler whose output is validated exactly like MCP, CLI,
   UI, and Code Mode plans.

The compiler frontend is last on purpose: the validated JSON graph, expression
ISA, and typed effect seams are the durable interface.
