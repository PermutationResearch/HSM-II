# Company OS MCP Server

Company OS now has a dedicated standalone MCP server package at:

```text
services/company-os-mcp-server/
```

It exposes the Company OS HTTP API as MCP tools for API health, companies,
dashboard, tasks, task audit events, memory, tool catalog discovery/calls, run
events, approvals/HITL, and evidence-backed phone-call intake from Voice
Commander.

## Operator contract

The server publishes this mandatory control-plane loop in its MCP initialization
instructions so clients receive it with the tool surface:

```text
identify → understand → govern → simulate → authorize
  → execute → verify → record
```

Read-only questions resolve company identity, gather relevant company/task
context, cite the evidence used, and stop without creating ledger noise.
Mutations must complete the full loop: consult approval policy, dry-run catalog
tools, obtain required authorization, independently re-read the resulting state
or immutable events, and use `company_os_append_task_evidence` to record the
outcome plus verification evidence in the canonical task trail. A successful
tool response alone is not completion evidence.

## Local stdio server

```bash
cd services/company-os-mcp-server
npm install
npm run build
HSM_COMPANY_API_BASE=http://127.0.0.1:3847 HSM_COMPANY_ID=<company-uuid> npm run mcp
```

Set `HSM_COMPANY_API_BEARER` when the Company OS API requires bearer auth.

## Grok Remote MCP bridge

The same package includes a stateful Streamable HTTP endpoint for an xAI/Grok
Remote MCP connector. It reuses the stdio server's Company OS handlers and
operator contract. It requires a separate inbound connector token plus a
server-held Company OS principal bound to exactly one `HSM_COMPANY_ID`:

```bash
cd services/company-os-mcp-server
npm run build
HSM_COMPANY_API_BASE=https://company-os.internal \
HSM_COMPANY_ID=<company-uuid> \
HSM_COMPANY_PRINCIPAL_TOKEN=<server-held-principal-token> \
HSM_COMPANY_PRINCIPAL_COMPANY_ID=<company-uuid> \
HSM_COMPANY_OS_REMOTE_MCP_TOKEN=<strong-random-grok-token> \
npm run start:http
```

The default endpoint is `http://127.0.0.1:3850/mcp`; terminate TLS at a
reverse proxy before exposing it to Grok. The remote default allowlist is
read-only (health, company list/get, document profile, dashboard, task list/get,
agent-run list, server-authoritative run story, memory search, approval
visibility, and task/run verification). Set
`HSM_COMPANY_OS_REMOTE_MCP_TOOLS` to an explicit alternate allowlist. Adding a
non-read-only tool also requires `HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1`,
and does not bypass Company OS confirmation, approval, governance, verification,
or receipt rules. The remote boundary always uses the `bound` approval mode, even if
the local stdio setting is permissive. The connector token is never sent to the
Company OS API.

The bridge enforces bearer authentication, exact tenant binding (including
nested tool arguments), bounded JSON bodies, rate limits, and optional Host /
Origin allowlists. See the package README for the full environment-variable
reference and the xAI Remote MCP request shape.

Every tool call also returns the transport-neutral
`hsm.company_os.result.v1` envelope in MCP `structuredContent`, with the
canonical redacted response under `data`, explicit outcome/governance/
verification/bounds metadata, and navigation-only Console links. The `content`
fallback is Markdown for Grok hosts that render only text. The envelope is a
projection, not another authority: a successful call is not proof of
verification, and missing/oversized data is disclosed rather than silently
truncated. Configure `HSM_COMPANY_OS_CONSOLE_ORIGIN` with an absolute HTTPS
origin if Grok should receive clickable Console deep links; links are omitted
when no trusted origin is configured.

For unattended bidirectional Beads settlement, the normal launcher also starts
`scripts/company-os-beads-outbox-worker.mjs` when `.env.br-bv.local` contains a
company id and the server-only `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN`. The launcher
binds the executor credential to that exact company with
`HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID`. Set `HSM_BEADS_OUTBOX_WORKER=0` only for
diagnostics. The worker uses governed Beads commands, stable canonical readback,
durable outbox receipts, and crash reconciliation; it does not retry an unknown
external outcome.

The worker holds its own identity rather than a copied owner token
(`docs/plans/2026-10-07-beads-outbox-worker-enrollment.md`):

1. On first start it opens an enrollment request with the executor credential.
   It logs a code, and the launcher prints where to approve it.
2. An owner or admin approves the matching code once in **Workspace →
   Governance → Beads outbox worker**.
3. The worker then collects a 60-minute access token and a single-use rotating
   refresh token. It keeps them in
   `~/.hsmii/beads-outbox-worker/<company>.json` (mode 0600) and renews them
   without a person.

The enrolled `beads-outbox-worker-*` agent holds no delegations. It works only
on the outbox executor lane, and only together with the host executor
credential.

To revoke the worker, deactivate its agent or revoke its tokens in Governance.
The worker logs an `ALARM` and requests a new enrollment.

`HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN` overrides enrollment, as
break-glass for diagnostics only. The worker no longer reads the binding
file's `HSM_PRINCIPAL_TOKEN`.

## Approval behavior

Approval modes, decided per client (2026-09-15, review finding AG-5):

| Mode | Who | What authorizes a mutation |
|---|---|---|
| `permissive` | trusted local automation only | nothing; opt-in via `HSM_COMPANY_MCP_APPROVAL_MODE=permissive` |
| `strict` | a human at a keyboard (the CLI, a local stdio session) | `confirm=true` typed by that human |
| `bound` | the Remote MCP boundary, always | `confirm=true` is intent, never authority. A write on one of the capped confirm-gated tools (`REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS`, only for the bridge's own principal) proceeds on it. Any other write is first sent to Company OS's external-effect approval route, keyed by a digest of the exact planned request (company, method, path, query and body, ignoring `idempotency_key` and `invocationId`). A grant a person approved for exactly that request is consumed once, with a host receipt. Otherwise a pending request is recorded (24 h) and its id is returned, or a recent rejection refuses it. Nothing is sent until admission succeeds. The admitting principal needs `company_os:tools`. Approvals cannot be decided through a bound session. Before 2026-10-15 this mode checked a cited `approval_id` on the client, and that check could be satisfied by any approved approval, never marked it consumed, and was not tied to the action; host admission replaced it. |

Mutating or approval-sensitive MCP tools require `confirm=true` by default:

- `company_os_record_task_decision`
- `company_os_dispatch_command`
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
