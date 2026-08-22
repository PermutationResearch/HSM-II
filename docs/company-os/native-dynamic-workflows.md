# Native Dynamic Workflows

Company OS can use dynamic workflows without becoming a generic agent-swarm
product or introducing a second execution engine.

The default path remains one HSM-II native ReAct worker with tools, evidence
artifacts, terminal outcomes, DRI ownership, and promotion gates. Dynamic
workflows are an opt-in planning artifact for tasks where one context window is
structurally weak: deep verification, large triage, tournaments,
loop-until-done debugging, research fan-out, evals, or rule mining.

The canonical source format, implemented Phase-1 compiler contract, v2 schema,
compile-time/runtime boundary, sole-ledger rule, and phased roadmap are defined
in [Workflow Authoring](workflow-authoring.md). Phase 1 remains in progress for
integration evidence; that document distinguishes compiler guarantees from
deferred runtime behavior.

Program pointer: Beads epic `hsm-80yk` and its phased child Beads.

## v1 Compatibility Tool Contract

Tool: `company_dynamic_workflow_run`

Actions:

- `plan` returns a typed workflow artifact and defaults `persist` to `false`.
- `record` returns the same artifact shape and defaults `persist` to `true`.
- An explicit `persist` boolean overrides either action default: `plan` with
  `persist: true` attempts persistence, while `record` with `persist: false`
  does not.

Schema:
[schemas/company_os_dynamic_workflow.v1.json](../../schemas/company_os_dynamic_workflow.v1.json)

Artifact kind: `workflow_plan`

Supported patterns:

- `classify_and_act`
- `fan_out_and_synthesize`
- `adversarial_verification`
- `generate_and_filter`
- `tournament`
- `loop_until_done`
- `triage_quarantine`
- `lightweight_eval`

Each artifact includes:

- measurable goal
- DRI
- token/agent/iteration budgets
- steps with roles and actions
- quarantine flag for untrusted inputs
- adversarial verification flag
- stop conditions
- artifact requirements
- desired/planned terminal outcome

The tool does not auto-spawn swarms. It creates a flat planning artifact that
an operator or worker can inspect and use through existing Company OS paths.

Persistence requires company context resolvable from `company_id`, the current
tool/environment scope, or task context. When no persistence is requested,
`persisted` is null. When persistence is attempted, `persisted.ok: true` is the
success evidence. `persisted.ok: false` reports a failed persistence attempt;
the surrounding "artifact ready" result must not be described as a successful
record.

The v1 `terminal_outcome` field is the plan's desired terminal outcome. It is
not evidence that any step ran or that a task, run, or workflow completed.

This v1 artifact is a compatibility input to the v2 definition model. The
strict converter preserves its ordered steps as a conservative `Sequence` of
`Task` nodes, maps supported DRI and budget declarations, and fails closed when
a plan cannot be represented safely. It deliberately does not infer parallel,
loop, review, or approval semantics from v1 role or pattern names. UUID and
timestamp fields do not affect the converted definition. v1 remains readable
for existing callers and stored evidence, but it is not a second workflow
language, ledger, scheduler, or execution engine. `workflow_pack.v1` is a
separate legacy format whose triggers, agents, emitted events, bodies, and DAG
semantics require a dedicated future migration rather than lossy conversion.

## Rust-Native Runtime Direction

The Rust-first direction maps to current Company OS:

| Requirement | Native Company OS surface |
| --- | --- |
| Rust ReAct worker | `src/company_os/http_worker.rs`, `src/company_os/rlm_repl.rs` |
| Rust MCP-compatible tools | `src/tools/company_os_tools.rs`, tool registry |
| Snapshot artifacts | `company_snapshot_session_run` |
| Ephemeral sessions | `company_workspace_session_run` |
| Artifact grading | cheap graders + `artifact_grade` metadata |
| Typed event ledger | `run_execution_events`, `hsm.company_os.action_event.v1` |
| Promotion gate | `promotion_gate`, trace-to-skill promotion contracts |
| GEPA optimizer | existing Python meta-harness / `hsm_gepa` lane, called as an optional optimizer |

## asupersync

`asupersync` is relevant only as a possible future structured-concurrency
substrate for high-scale workflow execution because it is Rust-native and
emphasizes region-owned tasks, cancellation correctness, capability-gated
effects, and deterministic replay tests.

Current status: optional experimental adapter lane, not the default runtime and
not part of the authoring/compiler slice. Company OS exposes the runtime status
in the Runtime Console and keeps the default worker on Tokio/native ReAct until
evals justify a switch.

Adoption gate:

1. prove `company_dynamic_workflow_run` artifacts improve artifact quality on held-out tasks;
2. implement an executor only through the governed runtime-expansion Beads and
   behind the existing typed event schema;
3. compare Tokio/current runtime vs asupersync on cancellation, memory, replay, and cost;
4. promote only if repeated evals show better terminal artifacts or lower cost.

## PyO3 and Python Tools

Python stays isolated by default. The `python-ffi` Cargo feature provides a PyO3 status bridge for deployments that intentionally embed Python in-process. GEPA remains safer as an out-of-process service unless a measured zero-copy use case beats the HTTP boundary.

## Anti-Bloat Rules

- Do not use workflows for routine single-turn work.
- Do not run multiple lanes by default.
- Do not let dashboards show activity without a next operator decision.
- Do not promote a workflow into a skill until repeated successful traces pass cheap grading and verifier/human gates.
