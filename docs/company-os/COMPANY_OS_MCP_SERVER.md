# Company OS MCP Server

Company OS now has a dedicated standalone MCP server package at:

```text
services/company-os-mcp-server/
```

It exposes the Company OS HTTP API as MCP tools for API health, companies,
dashboard, tasks, task audit events, memory, tool catalog discovery/calls, run
events, approvals/HITL, and evidence-backed phone-call intake from Voice
Commander.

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
- `company_os_upsert_customer`
- `company_os_create_customer_request`
- `company_os_promote_customer_request_to_task`
- `company_os_ingest_email_operator_item`
- `company_os_propose_email_reply`

This server does not maintain a separate approval ledger. It wraps existing Company OS approval surfaces:

- task policy decisions: `POST /api/company/tasks/{task_id}/decision`
- human review queue: `POST /api/company/tasks/{task_id}/requires-human`
- tool execution resume: `POST /api/company/companies/{company_id}/tools/executions/{execution_id}/resume`
- HITL scheduler: `/api/company/hitl/*`

For trusted local automation only, `HSM_COMPANY_MCP_APPROVAL_MODE=permissive` disables the client-side `confirm=true` guard.

## Voice Commander phone-call intake

Voice Commander does not create a parallel CRM or task ledger. An approved call
handoff follows this sequence:

```text
verified call summary + evidence refs
  -> customer/prospect upsert
  -> idempotent customer request (source=phone, source_ref=call/handoff ID)
  -> canonical Company OS task + flat Bead promotion
  -> optional email operator item
  -> suggested reply pending separate human approval
```

The MCP tool schemas intentionally expose no raw-transcript or recording input.
Nested metadata is rejected when it contains transcript, recording payload,
audio, credential, token, password, or secret keys. Evidence crosses the
boundary as bounded references such as
`call_123#00:01:22-00:01:31`; an operator-approved summary may cross separately.
The email tools never call the decision/send endpoint.

## Tool catalog sequence

Company OS enforces the same strict sequence over MCP as it does over HTTP:

1. `company_os_discover_tools`
2. `company_os_describe_tool`
3. `company_os_call_tool`

`company_os_call_tool` defaults to `dry_run=true`. Non-dry-run calls require explicit confirmation.
