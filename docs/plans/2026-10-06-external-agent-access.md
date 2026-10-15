# External agent access: sign-in, discovery, identity, customers

Status: plan, 2026-10-06. Step 1 in progress on `feat/external-agent-access`.
Tracker: Beads epic `hsm-external-agent-access-r14t` (steps = `.1`–`.5`; step 1 slices = `.1.1`–`.1.4`).

## Problem

Company OS can be operated only by its own people and the agents it creates.
An outside agent (Claude, ChatGPT, a partner's A2A agent) has no supported way
to find Company OS, sign in as a particular person, or act on a customer's
behalf. Verified against the code on 2026-10-06:

| Gap | Evidence |
|---|---|
| Discovery | No `/.well-known/` route in `src/`, `services/`, `web/company-console/app`, or `web_interface/`. No OpenAPI document for Company OS's own API (`openapi_connector.rs` ingests *other* APIs). No A2A agent card. |
| Outside-agent sign-in | The remote MCP bridge compares every request with one shared secret, `HSM_COMPANY_OS_REMOTE_MCP_TOKEN` (`services/company-os-mcp-server/src/remote-mcp-config.ts:219`, called at `http-mcp-server.ts:416`). Every tool call is attributed to one process-wide actor (`client.ts:200`). Sessions are not bound to a caller. |
| Customer as a user | `company_customers` has no login, no link to `human_identities`, and no RLS. Tenancy is per company only (`company_set_tenant_context`). |
| Verifiable agent identity | Tokens are `hsmp_` + 32 random bytes, stored as SHA-256 (`work_package_governance.rs:553-566`). No JWT/JWKS for Company OS (`src/auth.rs` is a legacy HS256 flow). Ed25519 signatures cover Console devices, run capability grants and events only. |
| Customer-facing surface | No customer endpoint or agent. `customer_requests` are operator-entered; email/calls/CRM live in the MailOps repo. |

## What already exists and is reused

The CLI sign-in (`src/company_os/cli_auth.rs`, `human_access::issue_cli_grant`,
migrations `20260930060000`, `20261002010000`, `20261002030000`) is already an
OAuth-shaped server for one hard-coded client:

- authorization-code + PKCE S256 and the device-code grant;
- approval is a device-signed request from an owner/admin human membership;
- approval creates an **isolated worker principal** (`company_agents`, adapter
  `companyos-cli`) holding one `company_delegations` row per scope, rooted at the
  human membership, clamped to the device authorization's expiry;
- access tokens (1 h) and rotating refresh tokens (refresh purpose marked in
  `company_cli_refresh_credentials`), all hashed;
- lapse triggers revoke the session when the membership, identity, device, or
  device authorization stops being live;
- the host enforces scopes per request through the delegation lookup
  (`admit_company_mutation_guard`, `required_principal_scope_for_tool`).

An outside agent session is the same object with three differences: the client
is identified by a URL instead of the literal `companyos-cli`, the person chooses
a subset of scopes on a consent screen, and the token is bound to one resource
(the MCP endpoint). Step 1 generalizes this machinery instead of building a
second permission system.

## Standards targeted (checked 2026-10-06)

- MCP authorization, revision **2026-07-28** (current):
  modelcontextprotocol.io/specification/2026-07-28/basic/authorization/.
  Resource server MUST publish RFC 9728 Protected Resource Metadata with
  `authorization_servers`; 401 carries `WWW-Authenticate: Bearer
  resource_metadata="…"`; 403 `insufficient_scope` for missing scope; MUST
  validate the token audience (RFC 8707 `resource`); MUST NOT pass the client's
  token to third-party upstreams. AS MUST publish RFC 8414 metadata including
  `code_challenge_methods_supported: ["S256"]`; PKCE S256 mandatory; refresh
  tokens rotate for public clients. Client registration preference:
  pre-registered → **Client ID Metadata Documents** (CIMD,
  draft-ietf-oauth-client-id-metadata-document) → DCR (RFC 7591, now MAY and
  deprecated). Redirect URIs exact-match; localhost or https only; show the
  redirect host on consent, warn for localhost.
- RFC 8414 (`issuer`, `authorization_endpoint`, `token_endpoint`,
  `response_types_supported`), RFC 9728 (`resource` required), RFC 9207 (`iss`
  in the authorization response).
- A2A **v1.0.1** (2026-05-28): card at `/.well-known/agent-card.json`; required
  `name, description, supportedInterfaces, version, capabilities,
  defaultInputModes, defaultOutputModes, skills`; `securitySchemes.oauth2` can
  point `oauth2MetadataUrl` at the RFC 8414 document; optional JWS `signatures`.

## Decisions

- **D1 Issuer lives on the Console origin.** Browser sign-in and device signing
  already live in Next (`/cli/authorize`, `requireHumanDeviceSession`), and Next
  already proxies `/api/cli-auth/*` to the Rust host. The issuer is the Console's
  public origin (new env `HSM_COMPANY_OS_PUBLIC_ORIGIN`); `/oauth/authorize`,
  `/oauth/token`, `/oauth/revoke` and `/.well-known/oauth-authorization-server`
  are Next routes that proxy to new Rust handlers. The Rust host stays private.
- **D2 Clients are identified by CIMD.** `client_id` is an https URL whose JSON
  document lists `client_name` and `redirect_uris`. The Rust host fetches it with
  an SSRF guard (https only, no redirects, public addresses only, 64 KiB cap,
  5 s timeout, cache by `Cache-Control`, never cache failures). No DCR (deprecated).
  The literal `companyos-cli` client keeps its current path unchanged.
- **D3 An outside agent session is an isolated worker.** Approval creates a
  `company_agents` row with `adapter_type='agent-app'`, name
  `agent-app-<20 hex>`, and one human-rooted delegation per chosen scope
  (`grant_source='human_agent_app_grant'`). The chosen scopes must be a non-empty
  subset of the seven CLI scopes, already reviewed for human-rooted grants.
  `adapter_config` records `client_id`, `client_name`, `redirect_uri`, `resource`.
  One live session per (membership, client_id); a new consent replaces it.
- **D4 Only owners/admins can approve in step 1.** Members and customers come in
  step 4, which adds a narrower scope set and per-customer row isolation.
- **D5 Tokens are audience-bound.** The session's `resource` is fixed at consent
  and returned by introspection. The MCP bridge refuses a token whose resource is
  not its own canonical URL. Agent-app tokens are also refused by the CLI proxy
  (`cli-proxy-server.ts`) so they cannot be replayed outside their audience.
- **D6 The bridge forwards the principal to its own host.** The bridge and the
  Rust host are one resource server under one issuer, so the bridge sends the
  verified access token to the host as `x-hsm-principal-token` (with its own
  transport bearer), and the host keeps enforcing delegations. This is not
  the forbidden pass-through: the token never leaves the issuer's trust domain.
  Each MCP session is bound to the principal that created it; another principal
  using that session id gets 404.
- **D7 Opaque tokens in step 1; JWT in step 3.** Introspection is an internal
  host endpoint called by the bridge. Signed JWT access tokens with a published
  JWKS come in step 3 so third parties can verify without calling us.
- **D8 Consent is device-signed.** The approve request is signed with the
  Console device key under proof domain `hsm.company_os.agent_app_grant.v1`,
  exactly like the CLI grant, and writes a `governance_events` receipt
  `human_agent_app_session_granted`.

## Steps

### 1. OAuth authorization server for outside agents (MCP sign-in)

Closes "outside-agent sign-in". Sub-slices, each landable alone:

- **1a Database.** New migration: `adapter_type='agent-app'` worker shape;
  widen `company_delegations_active_identity_chk` with a third, separate
  branch for `grant_source='human_agent_app_grant'` (CLI branch byte-identical);
  extend `company_human_cli_delegation_root_is_live` and
  `company_human_cli_sessions_lapse` to accept the agent-app worker shape;
  new `company_human_agent_app_session_issue(company, device_authorization,
  agent_name, idempotency_key, client_id, client_name, redirect_uri, resource,
  scopes[], access_hash, refresh_hash)`; let the refresh/access/revoke routines
  accept both worker shapes. Proven by migration replay plus psql probes.
- **1b Rust host.** CIMD fetcher with the SSRF guard; `POST
  …/human-access/agent-app-grants` (device-signed consent → issue + encrypted
  exchange row); RFC 6749 token handler (`authorization_code`, `refresh_token`)
  with `resource` check; revoke; internal introspection for the bridge.
- **1c Console.** `/oauth/authorize` consent page (client name, client host,
  redirect host with localhost warning, company, per-scope checkboxes);
  `/oauth/token` and `/oauth/revoke` form-encoded proxies; RFC 8414 metadata
  route; `iss` on the redirect (RFC 9207).
- **1d MCP bridge.** RFC 9728 metadata at
  `/.well-known/oauth-protected-resource<path>`; `WWW-Authenticate` with
  `resource_metadata`; token verification through introspection producing a
  principal; session→principal binding; per-principal actor and downstream
  principal token; 403 `insufficient_scope` from host delegation refusals.
  The shared token stays as an opt-in operator fallback, off by default.

Done when: an MCP client that supports the 2026-07-28 authorization spec can
discover, sign a person in, call a tool attributed to that person's session,
refresh, and be cut off when the person's membership lapses.

### 2. Discovery documents

- Console: `/.well-known/oauth-authorization-server` (1c) and
  `/.well-known/openid-configuration` alias only if a target client needs it.
- Bridge: protected resource metadata (1d).
- A machine-readable OpenAPI 3.1 document for the public `/api/company/*`
  surface, generated from the route table rather than hand-written, served at
  `/.well-known/openapi.json` on the Console.
- Website (`web_interface/`): a short "Connect an agent" page linking the above.

### 3. Verifiable agent identity

- Signed JWT access tokens (EdDSA, kid-rotated keys held by
  `signing_broker.rs`), `aud` = resource, `sub` = agent-app principal,
  `act` = approving membership, `scope`, `cnf` reserved for later DPoP.
- JWKS at `jwks_uri` in both metadata documents.
- Revocation remains authoritative in the database: the host checks the token
  id on every request; JWTs only let third parties verify offline.
- Optional: RFC 9421 HTTP message signatures for agents that hold their own
  keys, and JWS-signed A2A cards (step 5).

### 4. Customers as users

- Customer identities: link `company_customers` to `human_identities`
  (passkey/email-link sign-in; no passwords), new membership role `customer`.
- Customer-rooted delegations for a narrow scope set (`customer:self_read`,
  `customer:requests`), so "customer C lets agent A read their data" is a
  delegation row, revocable by C.
- Row isolation by customer: `app.current_customer_id` alongside the company
  tenant context, and RLS on `company_customers`, `customer_requests`,
  `company_customer_source_records` and the workflow value/procurement events.
  Roll out with policies created DISABLED and a backfill check first; enabling
  RLS without policies blanks tables (see `project_rls_tenancy_posture`).

### 5. Something customers and their agents can talk to

- A customer-facing agent endpoint (MCP resource + A2A JSON-RPC binding)
  answering with only the signed-in customer's data, and filing
  `customer_requests` with `source='customer_agent'` for operator review.
- A2A agent card at `/.well-known/agent-card.json` with `securitySchemes.oauth2`
  pointing `oauth2MetadataUrl` at the step-1 metadata.
- Decide whether email/calls/CRM move from MailOps or stay behind it; the
  customer endpoint calls MailOps through its existing approval gates either way.

## Non-goals for step 1

Dynamic client registration, OpenID Connect ID tokens, the client-credentials
grant, member/customer approvers, JWTs, and any change to the CLI client's
contract (frozen at fe62907e).

## Risks

- Widening a security CHECK: the CLI branch stays byte-identical and probes
  cover both refuse paths.
- SSRF through CIMD fetch: guarded resolver, no redirects, size/time caps,
  tests against private ranges.
- Audience leaks: agent-app tokens refused by the CLI proxy; bridge rejects
  tokens whose resource differs.
- The shared operator token must not silently remain the default once OAuth
  works; the config flag defaults off and startup logs which mode is active.
