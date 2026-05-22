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

## Schema additions

Migration: [`migrations/20260428143000__connector_sessions_and_triggers.sql`](../../migrations/20260428143000__connector_sessions_and_triggers.sql)

It adds:

- richer fields to `connector_accounts`,
- `company_connector_sessions`,
- `company_trigger_subscriptions`.

## Current limitations

- This is a control-plane/product-layer slice, not a full hosted SaaS integration marketplace.
- OAuth token exchange for Company OS connectors is still only partially wired; the repo already had appliance-style PKCE state machinery, but this slice does not finish provider-specific OAuth flows.
- Trigger execution delivery is not yet hooked into a background dispatcher; this slice stores subscriptions and discovery context first.
- Discovery is heuristic and template-based, not yet learned or telemetry-ranked.

## Next recommended steps

1. Connect Company OS connector accounts to the existing MCP PKCE/OAuth appliance flow.
2. Add trigger delivery workers that turn active subscriptions into Company OS tasks or agent-chat wakeups.
3. Make connector discovery aware of actual tool schemas from `company_tool_catalog`.
4. Add console UI for linked accounts, sessions, and trigger subscriptions.
