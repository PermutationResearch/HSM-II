# Company OS MCP Server

Dedicated stdio MCP server for the Company OS HTTP API.

It exposes Company OS tasks, memory, tool catalog workflows, run events,
approval/HITL endpoints, and the Gestion Velora customer-intake/email handoff as
MCP tools. Mutating or approval-sensitive tools require `confirm=true` by
default.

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

## Voice Commander / Gestion Velora handoff

The phone-call bridge uses the existing Company OS customer and task ledger:

1. `company_os_upsert_customer` creates or updates a customer/prospect by a
   stable `external_ref`.
2. `company_os_create_customer_request` forces `source=phone` and uses
   `source_ref` to make retries idempotent.
3. `company_os_promote_customer_request_to_task` promotes that request into the
   canonical Company OS task and flat Bead routing contract.
4. `company_os_ingest_email_operator_item` places an approved call summary in
   the email queue as `pending_draft`.
5. `company_os_propose_email_reply` adds a suggested reply; Company OS leaves it
   `pending_approval` for a separate human verifier and does not send it.

All five tools require confirmation in strict mode. Their schemas accept
approved summaries, structured metadata, and evidence references. They do not
accept raw transcript or recording parameters, and nested transcript, audio,
credential, and secret fields are rejected before an HTTP request is made.

## Tool Catalog Flow

Company OS enforces discover -> describe -> call for catalog tools:

1. `company_os_discover_tools`
2. `company_os_describe_tool`
3. `company_os_call_tool`

`company_os_call_tool` defaults to `dry_run=true`; non-dry-run calls require `confirm=true` in strict mode.
