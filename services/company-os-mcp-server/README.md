# Company OS MCP Server

Dedicated stdio MCP server for the Company OS HTTP API.

It exposes Company OS tasks, memory, tool catalog workflows, run events, and approval/HITL endpoints as MCP tools. Mutating or approval-sensitive tools require `confirm=true` by default.

## Run

```bash
cd services/company-os-mcp-server
npm install
npm run build
HSM_COMPANY_API_BASE=http://127.0.0.1:3847 HSM_COMPANY_ID=<company-uuid> npm run mcp
```

## Environment

- `HSM_COMPANY_API_BASE` or `HSM_COMPANY_API_URL`: Company OS API base. Defaults to `http://127.0.0.1:3847`.
- `HSM_COMPANY_API_BEARER` or `HSM_COMPANY_API_TOKEN`: optional bearer token.
- `HSM_COMPANY_ID`: default company UUID for tools that accept `company_id`.
- `OUROBOROS_ACTOR_ID` or `HSM_COMPANY_TASK_ACTOR`: actor recorded for approval and HITL calls.
- `HSM_COMPANY_MCP_APPROVAL_MODE`: `strict` by default. Set `permissive` only for trusted local automation.

## Approval Model

The server does not invent a new approval ledger. It wraps existing Company OS endpoints:

- `company_os_record_task_decision`
- `company_os_set_task_requires_human`
- `company_os_resume_tool_execution`
- `company_os_hitl_should_pause`
- `company_os_hitl_record_override`
- `company_os_hitl_preferences`

In strict mode, mutating tools return an `approval_required` error unless the caller passes `confirm=true` after explicit operator approval.

## Tool Catalog Flow

Company OS enforces discover -> describe -> call for catalog tools:

1. `company_os_discover_tools`
2. `company_os_describe_tool`
3. `company_os_call_tool`

`company_os_call_tool` defaults to `dry_run=true`; non-dry-run calls require `confirm=true` in strict mode.
