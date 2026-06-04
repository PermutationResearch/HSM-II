# Native Dynamic Workflows

Company OS can use dynamic workflows without becoming a generic agent-swarm product.

The default path remains one HSM-II native ReAct worker with tools, evidence artifacts, terminal outcomes, DRI ownership, and promotion gates. Dynamic workflows are an opt-in planning artifact for tasks where one context window is structurally weak: deep verification, large triage, tournaments, loop-until-done debugging, research fan-out, evals, or rule mining.

## Tool Contract

Tool: `company_dynamic_workflow_run`

Actions:

- `plan` returns a typed workflow artifact.
- `record` returns and persists the workflow artifact to shared Company OS memory.

Schema: `schemas/company_os_dynamic_workflow.v1.json`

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
- terminal outcome

The tool does not auto-spawn swarms. It creates the workflow plan that an operator, worker, or future scheduler can execute safely.

## Rust-Native Runtime Direction

The pasted Rust-first architecture maps cleanly to current Company OS:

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

`asupersync` is relevant as a future structured-concurrency substrate for high-scale workflow execution because it is Rust-native and emphasizes region-owned tasks, cancellation correctness, capability-gated effects, and deterministic replay tests.

Current status: optional experimental adapter lane, not the default runtime. Company OS exposes the runtime status in the Runtime Console and keeps the default worker on Tokio/native ReAct until evals justify a switch.

Adoption gate:

1. prove `company_dynamic_workflow_run` artifacts improve artifact quality on held-out tasks;
2. implement a small executor behind the existing typed event schema;
3. compare Tokio/current runtime vs asupersync on cancellation, memory, replay, and cost;
4. promote only if repeated evals show better terminal artifacts or lower cost.

## PyO3 and Python Tools

Python stays isolated by default. The `python-ffi` Cargo feature provides a PyO3 status bridge for deployments that intentionally embed Python in-process. GEPA remains safer as an out-of-process service unless a measured zero-copy use case beats the HTTP boundary.

## Anti-Bloat Rules

- Do not use workflows for routine single-turn work.
- Do not run multiple lanes by default.
- Do not let dashboards show activity without a next operator decision.
- Do not promote a workflow into a skill until repeated successful traces pass cheap grading and verifier/human gates.
