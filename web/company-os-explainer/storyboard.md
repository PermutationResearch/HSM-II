# Company OS explainer storyboard

Format: 16:9, 1920×1080 motion graphic. The voiceover script is burned into the
video as timed captions and exported again as WebVTT. Openvid can be used for a
human voice track and finishing edit.

## Beats and voiceover script

1. **The problem** — A useful answer can vanish when the chat ends. Company OS keeps the owner, next step, run, and evidence connected.
2. **Product value** — Company OS is a self-hostable control plane for delegated work. It connects companies, tasks, agents, runs, memory, and governed actions, so people can see what is underway, inspect outcomes, and resume across turns. Humans stay in charge where policy requires a decision.
3. **Code map** — Company Console is the operator surface. Its Next server binds a signed-in person to a company and routes the turn. Rust `hsm_console` owns the worker API; the shared runtime manages agent turns; PostgreSQL stores company, task, run, governance, and evidence records.
4. **Core abstractions** — Company scopes data. A goal names the outcome; a task owns accountable work; a run is one attempt. Events form the execution trail; artifacts and receipts support results and authority. Scoped memory can inform future work. Governance makes permissions and human approvals explicit.
5. **Life of a query** — For a blocked task, the Console checks the operator session and company scope. The turn engine selects a route. Work-like requests prepare task context, record a run, and call `execute-worker`. Progress returns as events for the operator.
6. **Execution trace** — The worker checks task state, dependencies, and execution authority before starting. It selects a backend, opens `RuntimeSession`, and runs through `TurnExecutor`. The runtime emits ordered events, handles cancellation, and returns a terminal outcome. This walkthrough follows source code; it is not live telemetry.
7. **Join-order planning** — Company OS sends scoped SQL to PostgreSQL; it has no custom relational join planner. This task/run join comes from the stale-run reconciler and matches both task ID and company ID. PostgreSQL estimates and chooses the plan for inner joins. The diagrams compare conceptual orders; use `EXPLAIN` for the actual database plan.
8. **Durable work** — The turn ends, but the task, run outcome, events, artifacts, and receipts stay inspectable. Memory can recover context, while policy keeps approval requirements visible. People can review the trail and choose the next action.
9. **Close** — One request enters. Accountable work continues. Company OS keeps the operator, execution, and evidence connected.

## Trace and join-plan provenance

The worker trace follows the AgentChat route, turn engine, worker dispatch,
Rust admission/runtime, and Postgres projection. The Company OS API was not
ready during production, so the trace is source-based rather than a capture of
live run events. The SQL shown below comes from
`src/company_os/http_ops.rs`, `reconcile_stale_auto_dispatch_runs`. The plan
alternatives are conceptual; no live `EXPLAIN` output is presented.

## Source notes

- Product path: `docs/company-os/CANONICAL_PRODUCT_PATH.md`, `docs/company-os/TASK_OS_SYSTEM_MAP.md`, and `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`.
- AgentChat transport binding: `web/company-console/app/api/agent-chat-reply/stream/route.ts`.
- Turn engine and runtime: `web/company-console/app/lib/agent-chat-turn-engine.ts` and `web/company-console/app/lib/agent-chat-turn-runtime.ts`.
- Worker planning and dispatch: `web/company-console/app/lib/agent-chat-stream-server.ts` and `web/company-console/app/lib/agent-chat-server.ts`.
- Worker admission: `src/company_os/http_worker.rs` and `crates/company-os-core/src/task_admission.rs`.
- Agent kernel and adapter: `crates/hsm-agent-core/src/agent.rs`, `crates/hsm-agent-runtime/src/lib.rs`, and `src/company_os/coding_worker_runtime.rs`.
- Run projection: `src/company_os/trace_stream.rs`.
- SQL example: `src/company_os/http_ops.rs`, `reconcile_stale_auto_dispatch_runs`.
