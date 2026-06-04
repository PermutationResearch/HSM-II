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
