# Executor.sh connector inventory

Research date: 2026-09-03 (America/Toronto)

## Executive finding

The canonical repository behind `executor.sh` is
[UsefulSoftwareCo/executor](https://github.com/UsefulSoftwareCo/executor). It is
an open-source, agent/client-neutral integration runtime: configure a provider
once, attach credentials and per-tool policy once, and expose the resulting
catalog to MCP-compatible agents. It is not an LLM model router and its
connector definitions do not need to name a model or inference provider.

There are two different inventories:

1. **Shipped runtime and named presets in the repository.** These are the
   protocols, adapters, auth templates, health checks, and curated examples
   that an Executor build knows how to add.
2. **The live integrations.sh discovery registry.** This is the long tail of
   provider surfaces, including records that are useful for discovery but are
   not directly connectable by Executor. Its rows are not equivalent to the
   repository's static presets and the two can drift independently.

For Company OS, the right boundary is: use integrations.sh as a typed,
provenance-carrying discovery source; use an Executor-compatible adapter as the
execution mechanism; keep Company OS as the owner of identity, policy,
approval, credentials references, idempotency, receipts, and bounded evidence.

## Source and method

The repository audit used the pinned GitHub tree commit
[`5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104`](https://github.com/UsefulSoftwareCo/executor/commit/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104).
The local read-only source archive was inspected; no upstream code was changed
and no provider credential or connector account was used.

The live catalog counts below came from:

- [`https://integrations.sh/api.json`](https://integrations.sh/api.json),
  `version: 1`, response `generatedAt:
  2026-09-03T21:30:45.790Z`.
- [`https://integrations.sh/api/domains.json`](https://integrations.sh/api/domains.json),
  `version: 1`, response `generatedAt:
  2026-08-31T09:11:58.147Z`.

These are time-stamped snapshots, not a claim that the live catalog is
immutable. The detailed response contained 5,517 records at capture time. Feed
labels overlap, so feed counts must not be summed.

## What Executor can connect

The README names first-party support for MCP servers, OpenAPI, GraphQL, and
Google Discovery. The package-level SDK README identifies the same three
connectable plugin packages, with Google Discovery implemented as an OpenAPI
provider adapter:

| Runtime surface | Executor package | What it does |
|---|---|---|
| MCP, remote or local stdio | `@executor-js/plugin-mcp` | Discovers and calls tools exposed by an MCP server. |
| OpenAPI / HTTP | `@executor-js/plugin-openapi` | Turns an OpenAPI document into callable tools; also accepts provider-specific spec adapters. |
| Google Discovery | `@executor-js/plugin-openapi/providers/google` | Fetches and converts Google Discovery documents into Executor-preserving OpenAPI. |
| GraphQL | `@executor-js/plugin-graphql` | Introspects and calls a GraphQL endpoint. |

Sources: [repository README](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/README.md#L15-L31),
[SDK plugin list](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/core/sdk/README.md#L128-L139),
[Google Discovery adapter](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/google/spec-format-adapter.ts),
[OpenAPI plugin registration](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/sdk/plugin.ts#L737-L758),
and [GraphQL plugin registration](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/graphql/src/sdk/plugin.ts#L1130-L1159).

## Shipped named presets

The following lists are the static provider/preset definitions found in the
pinned source tree. They are intentionally separate from the live registry
counts below.

### Generic OpenAPI presets — 17

Figma; Stripe; GitHub REST; Vercel; Neon; OpenAI; Sentry; PostHog; Exa; Exa
Websets; Axiom; Asana; Twilio; DigitalOcean; Val Town; Resend; Spotify.

Source: [`packages/plugins/openapi/src/sdk/presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/sdk/presets.ts#L52-L193).

These are actual OpenAPI URLs, not merely brand labels. Several include
provider-specific OAuth templates, spec overrides, icons, or health checks.

### Google Discovery presets — 22 definitions, 21 active catalog rows

The source definitions are:

Calendar; Meet; Gmail; Sheets; Drive; Docs; Slides; Forms; Tasks; People;
Photos Library; Photos Picker; Chat; Keep; YouTube Data; Search Console;
Classroom; Admin Directory; Admin Reports; Apps Script; BigQuery; Cloud
Resource Manager.

`Google Keep` is deliberately marked `unsupported-user` and is filtered out of
the exported `googleCatalog`, leaving 21 active catalog rows. The source also
exports two bundle descriptors—`Google` and `Google Photos`—but the active
catalog is built from the supported per-service rows rather than counting those
descriptors as extra live integrations.

Source: [`packages/plugins/openapi/src/providers/google/presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/google/presets.ts#L31-L53),
[service definitions](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/google/presets.ts#L52-L235),
and [active catalog filter](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/google/presets.ts#L328-L353).

### Microsoft Graph — one bundle descriptor plus 27 scope slices

The 27 selectable slices are:

1. Profile
2. My Graph Operations
3. Outlook Mail
4. Outlook Calendar
5. Outlook Contacts
6. To Do Tasks
7. Planner
8. OneDrive Files
9. Excel Workbooks
10. SharePoint Sites
11. OneNote
12. Teams Chats
13. Teams Channels
14. Meetings and Calls
15. Users
16. Groups
17. Directory
18. Applications
19. Identity and Governance
20. Admin and Reports
21. Security and Compliance
22. Devices and Intune
23. Education
24. Microsoft Search
25. External Connections
26. Solutions and Employee Experience
27. Platform Services

The important implementation detail is that these are scoped slices of the
Microsoft Graph OpenAPI surface, each with path selection and OAuth scopes. The
default productivity/files/collaboration selection contains 12 slices; it is
not the full 27-slice graph. The exported `Microsoft Graph` descriptor is a
bundle concept, while `microsoftCatalog` exposes the 27 operational catalog
rows.

Source: [`packages/plugins/openapi/src/providers/microsoft/presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/microsoft/presets.ts#L34-L74),
[27 scope slices](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/microsoft/presets.ts#L74-L460),
[default selection](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/microsoft/presets.ts#L462-L479),
and [catalog projection](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/openapi/src/providers/microsoft/presets.ts#L538-L577).

### GraphQL presets — 5

GitHub GraphQL; GitLab; Linear; Monday.com; AniList.

Source: [`packages/plugins/graphql/src/sdk/presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/graphql/src/sdk/presets.ts#L11-L55).

### MCP presets — 12 remote, 1 local stdio

Remote MCP:

1. DeepWiki
2. Slack
3. Context7
4. Browserbase
5. Firecrawl
6. Neon
7. Axiom
8. Stripe
9. Linear
10. Notion
11. Sentry
12. Cloudflare

Local stdio MCP:

- Chrome DevTools, launched with `npx -y chrome-devtools-mcp@latest`.

Source: [`packages/plugins/mcp/src/sdk/presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/mcp/src/sdk/presets.ts#L59-L180).

The MCP plugin defaults to excluding all stdio presets. Stdio is an explicit
trusted-local opt-in (`dangerouslyAllowStdioMCP`); the source warns that a
stdio subprocess inherits the parent environment. This is a security boundary,
not just a transport preference. See [the MCP plugin gate](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/mcp/src/sdk/plugin.ts#L932-L980).

### Curated Codex cards — 5, not generic remote connectors

The MCP preset module also exposes five machine-local or Codex-projected cards:

- Messages
- Computer Use
- Chrome
- OpenAI Developer Docs
- Computer History

These cards are searchable onboarding entries. They are not five ordinary
remote MCP endpoints: some depend on a local Codex/Computer Use installation,
and Computer Use/Chrome are driven through a projected `node_repl` surface.
Their command recipes are intentionally resolved by a local scanner rather
than embedded as a portable remote connector URL.

Source: [`packages/plugins/mcp/src/sdk/codex-plugin-presets.ts`](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/mcp/src/sdk/codex-plugin-presets.ts#L89-L164).

## Live integrations.sh registry

The detailed `api.json` snapshot contained 5,517 surface records:

| Registry kind | Records | Directly connectable by Executor’s three protocol plugins? |
|---|---:|---|
| MCP | 1,297 | Yes |
| OpenAPI | 3,505 | Yes |
| GraphQL | 116 | Yes |
| CLI | 599 | No; discovery metadata only for the current Executor protocol set |
| **Total** | **5,517** | **4,918 connectable / 599 CLI-only** |

The connectable records cover 2,946 unique domains in the detailed snapshot.
The separately generated domain index contained 3,358 domain rows at its older
capture time; a domain row can represent zero, one, or multiple surfaces. This
is why “domains,” “surface records,” and “named presets” must not be treated as
the same metric.

### Feed provenance

Feed labels are overlapping source/provenance labels. Counts below are the
number of distinct records carrying each label within that kind:

| Kind | Feed counts |
|---|---|
| OpenAPI | `apis-guru` 2,067; `discovered` 1,370; `curated` 65; `override` 3 |
| MCP | `discovered` 390; `openai` 768; `claude` 222; `curated` 18 |
| GraphQL | `discovered` 89; `graphql-apis` 21; `curated` 5; `override` 1 |
| CLI | `discovered` 577; `cli-seed` 16; `curated` 6 |

The live curated MCP list is not identical to the repository’s 12 remote MCP
presets. For example, the live curated rows include Figma, Todoist, Shopify,
GitHub, PostHog, Vercel, Exa, Monday.com, and Resend in addition to some of
the static set. Catalog metadata can therefore change without a matching
static-preset change in the repository.

### Surface resolution and stable identity

An `api.json` row may omit a usable locator. In the capture, 113 MCP rows,
1,251 OpenAPI rows, and 2 GraphQL rows had no direct `connectUrl`; CLI rows have
no connect URL by design. Executor’s catalog client therefore:

1. searches the server-side `/api/search` endpoint;
2. filters the result to `mcp`, `openapi`, or `graphql`;
3. fetches `/api/<domain>/surface` when it needs the actual target;
4. selects the MCP endpoint, OpenAPI spec URL, or GraphQL endpoint by surface
   type; and
5. carries the registry surface `slug` as the stable identity for that
   particular product surface.

This matters because one domain can expose several independent products and
their actual endpoints can live on another host. The captured example for
`github.com` has MCP, OpenAPI, GraphQL, and CLI rows; its MCP target is on
`api.githubcopilot.com`, not on the GitHub marketing domain.

Source: [Executor’s integrations registry source](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/core/integrations-registry/src/registry.ts#L16-L24),
[catalog search and surface resolver](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/react/src/lib/integrations-sh-catalog.ts#L1-L9),
[connectable-kind filter](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/react/src/lib/integrations-sh-catalog.ts#L21-L29),
[surface resolution](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/react/src/lib/integrations-sh-catalog.ts#L214-L300),
and [live GitHub surface data](https://integrations.sh/api/github.com/surface).

## Auth, secret, and infrastructure plugins

These packages appear under `packages/plugins`, but they are not business
connectors. They supply credential storage, UI, policy grouping, or internal
provider composition:

| Package / component | Role | Connector? |
|---|---|---|
| `@executor-js/plugin-onepassword` | Reads credentials from 1Password accounts/vaults. | No; secret provider. |
| `@executor-js/plugin-keychain` | Uses macOS/iOS Keychain, Linux Secret Service, or Windows Credential Manager. | No; secret provider. |
| `@executor-js/plugin-encrypted-secrets` | AES-256-GCM encrypted DB-backed secrets for self-hosting. | No; secret provider. |
| `@executor-js/plugin-file-secrets` | Local XDG JSON secret store, explicitly documented as plaintext. | No; secret provider. |
| `@executor-js/plugin-workos-vault` | WorkOS Vault settings/provider UI. | No; secret provider UI. |
| `@executor-js/plugin-desktop-settings` | Desktop-sidecar connection settings handoff. | No; settings surface. |
| `@executor-js/plugin-toolkits` | Groups connections and applies tool policy patterns. | No; governance/infrastructure. |
| `@executor-js/plugin-provider-service-split` | Internal Google/Microsoft provider/service composition and migration support. | No; provider infrastructure. |

Sources: [keychain README](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/keychain/README.md),
[file-secrets README](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/file-secrets/README.md),
[encrypted secrets implementation](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/encrypted-secrets/src/index.ts#L1-L23),
[1Password implementation](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/onepassword/src/sdk/plugin.ts#L1-L24),
[WorkOS Vault provider](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/workos-vault/src/react/secret-provider-plugin.ts),
and [toolkit policy implementation](https://github.com/UsefulSoftwareCo/executor/blob/5e4da2af3d1391cbebd0c3d9f2217e4ba41d6104/packages/plugins/toolkits/src/server.ts#L1-L30).

## What this means for Company OS

The current Company OS integration direction is compatible with Executor, with
four implementation rules:

1. **Normalize protocol, not brand.** The canonical identity should include the
   registry surface kind and slug (`mcp`/`openapi`/`graphql` + stable surface
   slug), not just a vendor domain. `github.com` can legitimately have four
   records and multiple connectable products.
2. **Keep discovery and execution separate.** `integrations.sh` may supply
   descriptions, icons, auth hints, spec overrides, and target-resolution
   facts. It should never become the authority for Company OS identity, policy,
   approvals, credentials, or effect settlement.
3. **Use the Executor seam for supported protocols.** OpenAPI, MCP, and
   GraphQL should each map to a typed adapter behind the same model-neutral
   request/response contract. A connector record must not contain `model`,
   `llm`, or inference-provider fields.
4. **Treat non-connectable rows honestly.** CLI records are valuable discovery
   metadata, but they need a typed, sandboxed CLI adapter before Company OS
   presents them as executable. The same rule applies to browser, webhook, or
   other future surfaces.

Recommended Company OS lifecycle:

```text
integrations.sh search
  -> surface resolution by kind + slug
  -> Company OS normalized record with basis/provenance
  -> human review / reputation / allowed-host policy
  -> credential reference binding (never a prompt secret)
  -> Executor adapter request
  -> governed effect claim
  -> bounded result + receipt + settlement
```

This preserves the useful Executor shape while retaining Company OS’s stronger
requirements around tenant identity, approvals, refusal receipts, idempotency,
and evidence.

## Limits of this audit

- The repository was audited at the pinned commit above; upstream may have
  changed after that commit.
- The detailed and domain-level integrations.sh captures have different
  `generatedAt` timestamps, so their totals are intentionally reported
  separately.
- No live connector call, OAuth exchange, MCP tool call, or external mutation
  was performed. The catalog audit establishes metadata and source structure,
  not provider reachability or credential validity.
- A direct GitHub API re-check was attempted but could not resolve
  `api.github.com` in this environment. The report therefore relies on the
  pinned read-only source archive and the previously captured first-party
  catalog responses.
