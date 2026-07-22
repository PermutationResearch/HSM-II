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

## What To Copy From integrations.sh

The useful lesson is not the exact UI or catalog. It is the software shape:

- One canonical data model powers the human page, the API response, and the agent-readable contract.
- Generated artifacts are produced from source feeds; operators fix the pipeline, not hand-edit generated records.
- Every public surface has a typed schema, a stable envelope, and a validation path.
- Discovery facts carry basis/provenance: declared, detected, discovered, seeded, or catalog.
- The site exposes machine-readable entry points first, not only prose docs.
- The UI is a browser for the same records the agents consume.

Company OS should use this pattern for every serious product surface:

```text
source facts
  -> normalizer / resolver
  -> typed Company OS document
  -> API envelope
  -> Workspace UI
  -> AgentChat tool
  -> proof receipt
  -> contract test
```

## Company OS Coding Contract

When adding a new Company OS capability, do not start with a loose page or a
one-off endpoint. Start with the record the system owns.

Required pieces:

- `schema`: a versioned schema string, for example
  `hsm.company_os.integration_discovery.v1`.
- `types`: TypeScript/Rust types that name the domain vocabulary directly.
- `basis`: how the system knows each fact, not just the fact itself.
- `policy`: ToolRegistry, reputation, approval, sandbox, and allowed-host
  guidance when the capability can affect real work.
- `receipts`: operator-readable evidence for what was found, created, changed,
  skipped, or blocked.
- `apiEnvelope`: `{ schema, generatedAt, ... }` or an equivalent stable
  envelope so consumers never shape-sniff anonymous JSON.
- `workspaceSurface`: a UI that renders the same canonical records the API and
  AgentChat use.
- `agentTool`: an AgentChat/ToolRegistry call path when the capability is useful
  to agents.
- `contractTest`: a focused test that checks the route, schema, bounded input,
  docs, and runtime/tool registration.

Avoid:

- Free-form JSON where typed records should exist.
- A UI-only feature with no API/agent contract.
- An API-only feature with no operator-readable proof.
- Generated files that are edited by hand.
- Claims in docs or marketing that do not map to a module, route, receipt, or
  test.

Definition of done:

- The page and API read from the same canonical data.
- The AgentChat tool returns the same schema as the route.
- Risk, credentials, and mutation behavior are explicit.
- The operator can see the install/action plan and receipts.
- The product-surface contract test fails if the slice drifts.

## Import Action (executor lane)

The executor half — turning a reviewed discovery document into real records —
is `POST /api/integrations-discovery/import` plus the agent tool
`company_integration_import`.

Request:

```json
{
  "providerKey": "stripe",
  "reviewed": true,
  "companyId": "<company uuid, optional>",
  "actor": "operator-name",
  "dryRun": false
}
```

Behavior and boundaries:

- `reviewed: true` is required; the route refuses unreviewed imports.
- Secret-bearing fields (`token`, `secret`, `api_key`, `auth_state`, ...) are
  rejected with HTTP 400. Credentials connect later via connector accounts or
  the vault, never through this lane.
- Creates a real health-check Bead via `br create` (same argument contract as
  the beads-viewer route). Reports `failed` with install guidance when `br`
  is unavailable.
- Upserts a secret-free connector-account draft (`status: needs_credentials`)
  through `PUT /api/company/companies/:company_id/connector-accounts` when a
  `companyId` is given; `skipped` otherwise.
- Tool blueprints are returned as `planned` candidates; catalog/adapter install
  stays a governed follow-up lane.
- Every step emits a typed receipt: `created`, `planned`, `skipped`, or
  `failed`. Response schema: `hsm.company_os.integration_import_response.v1`.

The planner/executor live in
`web/company-console/app/lib/integration-import.ts` with injectable IO, so the
behavior test (`scripts/integration-discovery-behavior.test.mjs`) exercises the
real logic without a live `br` binary or console API.

## Workspace Surface

The Connectors page (`/workspace/credentials`) has a **Discovery** tab backed
by `CompanyIntegrationDiscoveryPanel`. It calls `/api/integrations-discovery`,
renders the same canonical documents as the API/agent tool, and exposes
dry-run and real import actions with receipt display.

## Next Slices

- Add a governed worker lane for live discovery from public docs/OpenAPI URLs.
- Promote reviewed tool blueprints into `company_tool_catalog` / external
  adapters through the existing governed install paths.
