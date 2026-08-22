# Company OS MCP Server

Dedicated stdio MCP server for the Company OS HTTP API.

## One-command companion connection

After the package is published, connect the current project to a model-free
Company OS companion stack with one command:

```bash
npx --yes @hsm/company-os-mcp-server connect codex
# or
npx --yes @hsm/company-os-mcp-server connect claude
```

`companyos connect` runs the installer and Compose definition embedded in that
exact npm release, pulls the matching versioned Company OS image, starts
Postgres and `hsm_console` in `companion` mode, verifies ledger health, and
generates the project-scoped host configuration from
`companyos.integration.json`. It does not fetch mutable files from the source
repository. Use `--no-start` when the stack already exists and only host
configuration should be regenerated. The harness-first command stays in the
terminal by default; pass `--open` to open the optional Console.
`COMPANY_OS_IMAGE` remains an explicit
operator override for prerelease or private-registry testing.

No provider key or model setting is requested. The host supplies its own model.
On first use, the MCP tools conduct the durable Passport flow:

1. `company_passport_start`
2. `company_passport_answer`
3. `company_passport_prepare` for human review
4. `company_passport_answer` to record the explicit authority/change-set confirmation
5. `company_passport_commission`

Commissioning creates a distinct `claude-code` or `codex` company agent, grants
eight bounded 30-day scopes, and writes owner/host credentials to private 0600
binding files under `HSMII_HOME` (default `~/.hsm-ii`). Credentials are never
written to `.mcp.json`, `.codex/config.toml`, command arguments, or MCP results.

It exposes Company OS tasks, memory, tool catalog workflows, run events,
approval/HITL endpoints, and the Gestion Velora customer-intake/email handoff as
MCP tools. Mutating or approval-sensitive tools require `confirm=true` by
default.

The MCP initialization response also publishes the mandatory operator contract:
identify → understand → govern → simulate → authorize → execute → verify →
record. Read-only work stops after grounded understanding; mutations must close
the complete loop and leave independently verified task-trail evidence.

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
- `HSM_COMPANY_PRINCIPAL_TOKEN` (or `HSM_PRINCIPAL_TOKEN`): optional verified principal credential.
- `HSM_COMPANY_PRINCIPAL_COMPANY_ID`: optional explicit company binding for the principal credential; defaults to `HSM_COMPANY_ID`.
- `OUROBOROS_ACTOR_ID` or `HSM_COMPANY_TASK_ACTOR`: actor recorded for approval and HITL calls.
- `HSM_COMPANY_MCP_APPROVAL_MODE`: `strict` by default. Set `permissive` only for trusted local automation.

## Lifecycle convergence proof

The lifecycle tools expose company-scoped task events, agent-run lease and
recovery fields, approved recovery executions, Beads outbox settlement, durable
projection health, and a snapshot-bound projection-proof scan. Follow each
projection proof `next_cursor` unchanged until `complete=true`; every page is
bound to the first page's `snapshot_as_of`, and `zero_drift=true` requires
complete current evidence with matching source revisions and counts.

`npm run proof:five-loop` is a destructive local acceptance harness: it creates
uniquely labelled governed proof Beads, kills the verified `hsm_console`
process once, and waits for automatic completion, recovery execution,
projection convergence, and an unattended supervision soak. Run it only
against a loopback, shell-supervised runtime backed by an isolated proof
database/company, and set all three explicit gates:

```bash
HSM_FIVE_LOOP_ISOLATED_RUNTIME=1 \
HSM_FIVE_LOOP_ALLOW_MUTATION=1 \
HSM_FIVE_LOOP_ALLOW_PROCESS_KILL=1 \
npm run proof:five-loop
```

The harness writes its durable readback artifact under
`artifacts/company-os-five-loop/`; it never treats process logs as acceptance
evidence.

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
