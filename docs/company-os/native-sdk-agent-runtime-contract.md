# Native SDK, Agent Definitions, Sessions, and Events

Company OS owns these contracts natively. OpenHands-style architecture is useful comparison material, but the default product path is HSM-II Company OS: Postgres ledger, native ReAct worker, Company OS tools, typed artifacts, and run execution events.

## Native Company OS SDK

`company-os-sdk/` is the public client surface for operators, external apps, and company-specific tools.

- TypeScript: `CompanyOSClient`, `parseAgentDefinitionMarkdown`, `createAgentFromDefinition`, `listRunEvents`, `appendRunEvent`.
- Python: `CompanyOSClient`, `parse_agent_definition_markdown`, `create_agent_from_definition`, `list_run_events`, `append_run_event`.
- OpenAPI: `company-os-sdk/openapi/company-os.openapi.yaml`.

The SDK should stay boring: authenticated HTTP client methods, typed event access, examples, and no hidden harness dependency.

## Markdown Agent Definitions

Schema: `schemas/company_os_agent_definition.v1.json`.

Agent definitions are markdown files with YAML frontmatter for routing/tool contracts and a markdown body for operating instructions.

```md
---
schema: hsm.company_os.agent_definition.v1
slug: finance-controller
name: Finance Controller
description: Owns cash, close, vendor risk, and finance evidence.
work_mode: decision_memo
context_budget:
  max_prompt_tokens: 9000
  max_tool_output_tokens: 3000
tools:
  - name: company_retrieval_program_run
    required: true
    permission: read
  - name: company_workspace_session_run
    permission: write
mcp:
  - name: ledger
    url: http://127.0.0.1:9001/mcp
    tools: [query_ledger]
runtime:
  ephemeral_workspace: true
  session_ttl_secs: 3600
---

# Mission

Produce evidence-backed finance decisions with a clear DRI and next operator decision.
```

Rust parser: `src/company_os/agent_definitions.rs`.

## Ephemeral Workspace Sessions

Tool: `company_workspace_session_run`.

Actions:

- `create` initializes an isolated session root with `uploads/`, `artifacts/`, and `session.json`.
- `get` reads session metadata.
- `close` marks the session closed without deleting files.

Default root is the system temp directory under `hsm-company-os-sessions`; override with `HSM_COMPANY_EPHEMERAL_SESSION_ROOT`.

This gives ReAct/tool runs a native scratch/session space without making the product depend on an external agent-server workspace.

## Unified Action/Event Schema

Schema: `schemas/company_os_action_event.v1.json`.

Existing `run_execution_events` are the canonical trace. The route keeps `grammar: operator_stream_v1` for compatibility and now exposes `schema: hsm.company_os.action_event.v1`.

SDK access:

- `GET /api/company/companies/{company_id}/agent-runs/{run_id}/execution-events`
- `POST /api/company/companies/{company_id}/agent-runs/{run_id}/execution-events`

Events should represent outcomes that can change an operator decision: tool starts/completions, state transitions, evidence artifacts, artifact grades, terminal outcome, owner/DRI handoff, and promotion gates.

### Detached tool calls

An operator can stop a run from waiting on one in-flight tool call without cancelling the call. The runtime-control operations `detach_tool_call` and `undetach_tool_call` (capability `run:tool_detach`, payload `call_id`, optional `reason`) go through the same authenticated, idempotent `POST …/agent-runs/{run_id}/control` route as every other control and are receipted the same way.

- On detach, the model receives a permanent stub as that call's tool result and the turn continues. The private tool-cycle journal keeps the stub as the exact result of the call, so crash replay stays byte-stable.
- When the detached call finishes, its real result is appended as a `run_execution_events` row with `event_type: tool_result_landed` (lane `detached_tool`, payload `call_id`, `turn`, `status`, `result`) **before** the next model call, and delivered to the model as a user-role message tagged `[detached result call_id=…]`. A second `tool_result` for the same id is never sent.
- `undetach_tool_call` holds the run's next model call until the detached call lands.
- A detach is accepted only while an executor is racing that exact call; otherwise the control is refused with `no_live_detachable_call`. Cancelling or stopping the run aborts its detached work.

Kernel: `ToolLifecycleState::Detached` is non-terminal; the exactly-once `ToolReceipt` is written at landing and carries `detached: true`.

### Background jobs (model-facing)

The `background_job` tool (Full worker lane only) lets the model `start` a registered tool without waiting, `schedule` it with `delay_secs`, `list` its jobs, `foreground` one (the next model call waits for it), or `cancel` one. A job is detached work keyed `bg-<job_id>`; its result lands as `[detached result call_id=bg-…]` like an operator detach. The inner tool is resolved through the run's own registry and checked against the sealed guardrail policy, so a denied tool cannot be reached by wrapping it. `company_os_background_jobs` is the ledger (one governance receipt per transition, `origin='system'`); a run holds at most 16 active jobs; cancelling the run settles every active job; a job still active after a restart is reconciled to `lost`, never re-run.

### Per-tool microcompaction

Every tool definition may declare a compaction policy (`#[tool(compaction = "rerun" | "pinned" | "clearable" | "from_receipt")]`, or `ToolDefinition::with_compaction`; legacy annotations derive it: read-only tools are `rerun`, everything else `pinned`). Before each model call the executor replaces stale (older than the newest two user turns), large (≥ 512 bytes) outputs of clearable tools with a stub `[microcompacted tool output call_id=… tool=… bytes=… restore=…]`, which can avert a full compaction. The declaration is `#[serde(skip)]` on the wire, so the serialized definitions, and therefore the provider prompt prefix, are unchanged. `ContextManager::restore_cleared` puts an output back only if it was cleared.

### Agent channel: delayed delivery and sibling addressing

`agent_channel` `send` accepts `delay_secs` (≤ 86400): the message takes its sequence and send receipt now and becomes visible to `read`, `await_reply`, and overdue-ack views at `deliver_at`. A direct `peer` may be `agent:<company agent name>` or `run:<sibling run id>`; both resolve inside the company only, and an unresolved addressee is refused with an `agent_channel.addressee_refused` receipt. The tool is admitted on every worker lane (scout lanes included); broadcast stays off by default.

### Run-tree spend ceiling

`POST …/agent-runs/:run_id/tree-budget` (MCP `company_os_set_run_tree_budget`) sets `company_os_run_tree_budgets.ceiling_micros` for the run's root. It is decided at every provider call of every run in the tree, before the network boundary: once recorded spend across the root's task and every spawned child task reaches the ceiling, the next model call is refused with a `run_tree_budget.refused` receipt (`severity='warning'`). Spend lands asynchronously, so the cap refuses the *next* call, never one in flight. Subagent spawn preparation reads the same row, with `HSM_SUBAGENT_MAX_TREE_SPEND_MICROS` as the deployment default.

### Model escalation (successor fork)

A run's HostModelBinding is immutable. `POST …/agent-runs/:run_id/escalate-model` (MCP `company_os_escalate_model`) runs the swap-parity gate for the candidate against the run's effective model: a failing candidate is recorded `refused` with a receipt and forks nothing; a passing one is recorded `pending`. `POST …/escalate-model/fork` (MCP `fork: true`) promotes the pending request into a two-branch successor fork (incumbent, escalated) at the run's latest terminal workflow frame; without such a frame it answers `escalation_requires_a_frame_boundary` and the request stays pending. Winner selection is the run-fork tooling's. The operator `set_model` runtime control is unchanged and independent.

### Prompt-prefix contract (hot spawn)

The AgentChat system prompt is one literal (`prompt_prefix::AGENT_CHAT_SYSTEM_PROMPT`) prepended every turn; the tool definitions serialize without host metadata. Every subagent spawn records `prompt_prefix_digest` (sha256 over the rendered prefix) and `prompt_prefix_mode` (`hot` when the child's prefix equals the parent's, `cold` otherwise) as immutable spawn identity. Today every delegated child is hot: role charters travel in the child task specification, not the system prompt, so the parent's provider cache serves the child.

### Shell command classification

`company_os_run_capability::shell_effect::classify` parses a command with tree-sitter-bash and returns `read_only`, `mutating`, or `unknown` with a reason code. Read-only requires every command in the tree to be an allowlisted reader without a forbidden flag (`find -delete`, `sed -i`, `git push`, …), and no file redirect, heredoc, process substitution, or subshell; unknown is never admitted as read-only. Read-only subagent roles (scout, researcher, reviewer, oracle) keep their parent's `bash` grant and command prefixes but may run only `read_only`-classified commands; the signed prefix ceiling still applies. The bash tool records `shell_effect`, `shell_effect_reason`, and `shell_programs` on every execution receipt.
