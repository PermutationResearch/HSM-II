# Company OS MCP Server

Company OS now has a dedicated standalone MCP server package at:

```text
services/company-os-mcp-server/
```

It exposes the Company OS HTTP API as MCP tools for API health, companies, dashboard, tasks, task audit events, memory, tool catalog discovery/calls, run events, and approvals/HITL.

## Local stdio server

```bash
cd services/company-os-mcp-server
npm install
npm run build
HSM_COMPANY_API_BASE=http://127.0.0.1:3847 HSM_COMPANY_ID=<company-uuid> npm run mcp
```

Set `HSM_COMPANY_API_BEARER` when the Company OS API requires bearer auth.

## Approval behavior

Mutating or approval-sensitive MCP tools require `confirm=true` by default:

- `company_os_record_task_decision`
- `company_os_set_task_requires_human`
- `company_os_append_memory`
- `company_os_call_tool` when `dry_run=false`
- `company_os_resume_tool_execution`
- `company_os_hitl_record_override`

This server does not maintain a separate approval ledger. It wraps existing Company OS approval surfaces:

- task policy decisions: `POST /api/company/tasks/{task_id}/decision`
- human review queue: `POST /api/company/tasks/{task_id}/requires-human`
- tool execution resume: `POST /api/company/companies/{company_id}/tools/executions/{execution_id}/resume`
- HITL scheduler: `/api/company/hitl/*`

For trusted local automation only, `HSM_COMPANY_MCP_APPROVAL_MODE=permissive` disables the client-side `confirm=true` guard.

## Tool catalog sequence

Company OS enforces the same strict sequence over MCP as it does over HTTP:

1. `company_os_discover_tools`
2. `company_os_describe_tool`
3. `company_os_call_tool`

`company_os_call_tool` defaults to `dry_run=true`. Non-dry-run calls require explicit confirmation.
