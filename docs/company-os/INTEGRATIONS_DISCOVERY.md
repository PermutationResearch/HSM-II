# Company OS Integration Discovery

Company OS adapts the useful idea from `UsefulSoftwareCo/integrationsdotsh`: a service should be discoverable as a machine-readable integration document, not as scattered docs, credentials, and random setup steps.

Company OS version:

- Input: a domain, URL, provider name, intent, category, or desired surface.
- Output: governed integration documents with surfaces, credentials, tool blueprints, policy, install plan, and receipts.
- Runtime boundary: the first slice is deterministic and seeded. It does not crawl the web, mutate connector accounts, or connect credentials.

## API

`GET /api/integrations-discovery?q=stripe&surface=openapi,webhook`

`POST /api/integrations-discovery`

```json
{
  "domain": "github.com",
  "desiredSurfaces": ["openapi", "webhook"],
  "limit": 3
}
```

## AgentChat Tool

AgentChat can call:

```text
company_integration_discover
```

Useful inputs:

```json
{
  "query": "stripe billing refunds",
  "desiredSurfaces": ["openapi", "webhook"],
  "limit": 3
}
```

The tool calls the bounded console route and returns the same discovery response as metadata. It is read-only: it does not create credentials, mutate connector accounts, or install tools by itself.

Response schema:

```text
hsm.company_os.integration_discovery_response.v1
```

Each result uses:

```text
hsm.company_os.integration_discovery.v1
```

## What A Result Contains

- `surfaces`: HTTP, OpenAPI, GraphQL, MCP, CLI, webhook, RSS, or browser lanes.
- `credentials`: auth kind, env/vault hints, scopes, and whether a secret is required.
- `toolBlueprints`: Company OS tool/adaptor candidates with permissions, approval mode, install target, and expected receipts.
- `policy`: ToolRegistry, reputation, connector account, sandbox, allowed host, max response, and mutation approval guidance.
- `installPlan`: create account, import surface, attach policy/reputation, run health check, attach to agent.
- `receipts`: discovery, surface declaration, and policy attachment receipts.

## Company OS Mapping

- OpenAPI/HTTP/GraphQL surfaces become `company_tool_catalog` candidates.
- MCP/CLI/browser/webhook surfaces become external-adapter candidates.
- Credentials belong in `connector_accounts`, env, or a vault-backed provider, never in prompts.
- Risky integrations require approval and reputation-aware routing.
- Setup and health checks should become Beads so operators can see what is connected and what still needs attention.

## Next Slices

- Add Workspace UI inside Connectors that calls `/api/integrations-discovery`.
- Let AgentChat call the route when a user says "connect X" or "what can we use for Y?"
- Add a governed worker lane for live discovery from public docs/OpenAPI URLs.
- Add an import action that turns a reviewed discovery document into connector accounts, OpenAPI tool sources, external adapters, and health-check Beads.
