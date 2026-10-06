# Company OS Connectors, Sessions, and Triggers

This document describes the first managed integration-platform layer added on top of the existing Company OS connector control plane.

## Why this exists

Before this slice, Company OS already had:

- connector templates,
- credential storage,
- connector records,
- OpenAPI/MCP tool-source ingestion,
- partial OAuth state handling,
- connector operation run records.

What it did **not** have was the product layer that ties those pieces together for real agent operations:

- linked accounts,
- connector sessions,
- trigger subscriptions,
- account-aware connector discovery.

## New surfaces

### Connector catalog

`GET /api/company/companies/:company_id/connectors/catalog`

Returns:

- built-in connector templates,
- configured connector counts by provider,
- linked-account counts by provider,
- tool-catalog counts by provider,
- active session and trigger counts.

Use this as the Company OS “integration marketplace” summary surface.

### Linked connector accounts

`GET /api/company/companies/:company_id/connector-accounts`

`PUT /api/company/companies/:company_id/connector-accounts`

Stores a company-scoped connected account record with:

- provider,
- account reference,
- optional connector key,
- optional user ref,
- optional credential provider key,
- scopes,
- auth state metadata,
- health/error fields.

This is the bridge between a configured connector and a real account the agent can act through.

### Connector sessions

`GET /api/company/companies/:company_id/connector-sessions`

`PUT /api/company/companies/:company_id/connector-sessions/:session_key`

Stores the operational session context for agent runs:

- linked accounts,
- preferred connectors,
- allowed toolkits,
- thread id,
- user ref,
- arbitrary context metadata,
- session status.

This is the per-run/per-user context surface missing from the earlier connector model.

### Trigger subscriptions

`GET /api/company/companies/:company_id/trigger-subscriptions`

`POST /api/company/companies/:company_id/trigger-subscriptions`

Stores trigger definitions with:

- connector/provider,
- account reference,
- event type,
- trigger kind (`webhook`, `poll`, `schedule`, `manual`),
- filters,
- action type/payload,
- optional target session key.

This is the durable routing layer needed for “when X happens, create or wake agent work”.

#### Trigger delivery (automation worker + HTTP)

Delivery is **fully wired** — not storage-only.

| Kind | How it fires |
|------|----------------|
| **`poll` / `schedule`** | Automation tick (~15s) in `hsm_console`; respects `filter_spec.cron` (5/6-field, e.g. `"0 9 * * *"`) when set, else `filter_spec.interval_sec` (default 300, min 30). Cron is measured from the last delivery (else creation), so a new subscription does not replay past occurrences. |
| **`webhook`** | `POST /api/company/webhooks/triggers/:subscription_id` with header `X-Company-OS-Trigger-Secret` matching `filter_spec.webhook_secret`. Optional JSON body is appended to the spawned task spec. **No Company OS API auth** — secret per subscription. |
| **`manual`** | `POST /api/company/companies/:company_id/trigger-subscriptions/:subscription_id/deliver` (authenticated). Optional `{ "event": { ... } }` in body. |

Supported **`action_type`**:

- `create_task` (`action_payload.title`, optional `specification`, `owner_persona`, `priority`).
- `company_script_run` — scheduled scripts with zero model calls (below).

#### `company_script_run` — script-only schedules

Runs an operator-placed executable and posts its stdout to a Company OS broadcast
channel. No agent, task, or model call is involved. Source: `src/company_os/script_run.rs`.

```json
{
  "connector_key": "company_os",
  "provider_key": "script",
  "event_type": "schedule",
  "trigger_kind": "schedule",
  "filter_spec": { "cron": "0 9 * * 1-5" },
  "action_type": "company_script_run",
  "action_payload": { "script": "disk-check.sh", "timeout_sec": 60, "channel": "script-runs" }
}
```

| Script result | Effect |
|---------------|--------|
| exit 0, non-empty stdout | stdout posted verbatim (secret-redacted, capped at 12,000 chars) |
| exit 0, empty stdout | silent |
| exit 0, last line `{"deliver": false}` (or Hermes' `{"wakeAgent": false}`) | silent; any other last-line control object is stripped |
| non-zero exit, timeout, spawn failure | failure alert posted to the same channel; `last_error` set |

Operator setup and containment:

- Disabled unless the console runs with `HSM_SCRIPT_RUN_ENABLED=1`. While disabled, scheduled
  runs are not attempted; a manual **Deliver now** is refused with a receipt.
- Scripts live in `<root>/<company_id>/`, root = `HSM_SCRIPT_RUN_DIR`, else `$HSMII_HOME/scripts`,
  else `~/.hsmii/scripts`. `action_payload.script` must be a bare file name; symlinks resolving
  outside the company directory, non-executable files, paths, and arguments are refused.
- The child runs with a cleared environment (`PATH`, `HOME`, `LANG`, `TZ`, `TMPDIR` plus
  `HSM_COMPANY_ID`, `HSM_TRIGGER_SUBSCRIPTION_ID`, `HSM_SCRIPT_RUN_ID`) in its own process group,
  killed on timeout (`timeout_sec` 1–300, default 60). It still runs as the console's OS user:
  this is not a filesystem sandbox.
- `webhook` triggers are rejected at creation and refused at run time.
- Scheduled runs are spawned off the automation tick; one run per subscription at a time.
- Receipts: `trigger_script_run_completed`, `trigger_script_run_failed`, and reason-coded
  `trigger_script_run_refused` (an unchanged scheduled refusal is receipted once).
- Delivery goes to Company OS agent channels only; external platforms (Slack, Telegram) via the
  governed gateway outbox are not wired for script output yet.

Outcomes are logged to **`company_trigger_delivery_log`** and **`governance_events`** (`trigger_delivered` / `trigger_delivery_failed`).

Console: **Workspace → Connectors** panel lists subscriptions, delivery log, webhook URLs, and **Deliver now**.

### Account-aware connector discovery

`POST /api/company/companies/:company_id/connectors/discover`

Input can include:

- `query`,
- `session_key`,
- `user_ref`,
- `category`,
- `limit`.

The response ranks connector templates using:

- configured connectors,
- linked accounts,
- optional session allowlist,
- query/category relevance.

This is the first step from “tool schemas exist” toward “the platform can recommend the right integration for this task and session”.

### BaseLayer browser hosting

BaseLayer is now a first-class connector template:

- `key`: `baselayer_browser`
- `provider_key`: `baselayer`
- category: `browser`
- native runtime: `provider_api`

The template maps to [BaseLayer](https://github.com/Lasdw6/BaseLayer)'s provider `/v1` contract:

- `GET /v1/health`, `/v1/hosts`, `/v1/stats`, `/v1/sessions`
- `POST /v1/sessions`
- `GET /v1/sessions/:sessionId`
- `POST /v1/sessions/:sessionId/activity`
- `DELETE /v1/sessions/:sessionId`

Agent workers can call the native tool:

```json
{
  "tool": "baselayer_browser_session",
  "params": {
    "action": "create",
    "api_base": "http://127.0.0.1:3000/v1",
    "runtime_profile": "baselayer-firecracker-headless-shell",
    "region": "us-east-2",
    "idempotency_key": "company-run-123",
    "provider": {
      "upstreamProvider": "hsm-company-os",
      "workflowId": "agent-chat-smoke"
    }
  }
}
```

Use environment variables instead of prompt-visible secrets when possible:

- `HSM_BASELAYER_API_URL` or `BASELAYER_API_URL`
- `HSM_BASELAYER_API_KEY` or `BASELAYER_API_KEY`

If you expose BaseLayer beyond a trusted network, follow its public API safety gates:

- enable `/v1`-only public mode,
- enable provider API-key auth,
- keep provider API-key config out of Git,
- place the listener behind a firewall or reverse proxy.

Connector account responses intentionally redact token-shaped `auth_state` values. Store only safe routing metadata in `auth_state` when possible; prefer env/vault-backed API keys for worker execution.

## Schema additions

Migration: [`migrations/20260428143000__connector_sessions_and_triggers.sql`](../../migrations/20260428143000__connector_sessions_and_triggers.sql)

It adds:

- richer fields to `connector_accounts`,
- `company_connector_sessions`,
- `company_trigger_subscriptions`.

## Current limitations

- This is a control-plane/product-layer slice, not a full hosted SaaS integration marketplace.
- Company OS's own provider-specific OAuth token exchange remains partial. Executor-backed connectors use Executor's completed OAuth flow instead: Company OS receives only the connection projection and never the provider credential.
- Discovery is heuristic and template-based, not yet learned or telemetry-ranked.
- BaseLayer integration uses the provider API directly; it does not vendor BaseLayer's Docker/Firecracker host runtime into this repo.

## Related surfaces (same integration plane)

- **Executor bridge:** `GET /api/company/connectors/executor/status`, `connect-url`, `connections`, and `POST .../connectors/executor/sync`. Company OS initializes one Streamable HTTP MCP session, preserves Executor's `mcp-session-id`, accepts bounded JSON or SSE responses, and reuses that session for status, handoff, watch, and sync. `connect-url` calls Executor's native `connections.createHandoff`, the native app watches `connections.list` through the bounded `connections` projection, and a newly visible account triggers a provider-scoped sync into `connector_accounts` and the tool catalog. Provider credentials remain inside Executor. See `src/company_os/executor_bridge.rs`.
- **Email operator queue:** `GET/POST .../email/operator-queue`, propose-reply, decision — human-in-the-loop outbound email. See `workspace_catalog.rs`.

## Next recommended steps

1. Connect Company OS connector accounts to the existing MCP PKCE/OAuth appliance flow.
2. Make connector discovery aware of actual tool schemas from `company_tool_catalog`.
3. Add `dispatch_worker` / agent-chat wakeup as additional trigger `action_type`s beyond `create_task` and `company_script_run`.
4. Promote `baselayer_browser_session` into `company_tool_catalog` seed data when tool-catalog seeding becomes the default for native tools.

For the per-bot workspace, terminal, browser, and Executor integration target,
see the [Agent computer runtime plan](../plans/2026-10-02-agent-computer-runtime.md).
