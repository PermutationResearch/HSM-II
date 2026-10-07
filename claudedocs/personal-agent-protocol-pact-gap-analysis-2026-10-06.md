# Personal Agent Protocol / PACT — verification and Company OS gap analysis

Date: 2026-10-06. Read-only analysis; no code changed.

## 1. What actually exists (verified)

| Claim | Verdict | Evidence |
|---|---|---|
| Sierra + Meta "Personal Agent Protocol" announced 2026-10-06; partners Genesys, Instinct, Rocket, Shopify, Stripe, Walmart; v0.1 spec + reference impl "later in October" | **Partially verified** — secondary sources only; primary Sierra post not found (`sierra.ai/blog/personal-agent-protocol` → 404) | [unite.ai](https://www.unite.ai/sierra-unveils-personal-agent-protocol-built-with-meta-and-partners/), [phemex](https://phemex.com/news/article/meta-and-sierra-launch-open-personal-agent-protocol-with-stripe-walmart-98994) |
| Design principles: website-first discovery; OAuth sessions (guest or signed-in, cross-channel); customer picks read-only vs write; company chooses exposure via web, MCP/OpenAPI APIs, or own agent | **Verified** (same secondary sources) | as above |
| Bret Taylor personally inviting participants | **Not found** | — |
| Decagon PACT exists, A2A + OAuth 2.0, Apache-2.0 | **Verified** | [repo](https://github.com/openpactprotocol/openpactprotocol), [spec](https://raw.githubusercontent.com/openpactprotocol/openpactprotocol/main/docs/spec.md), [Decagon blog](https://decagon.ai/blog/personal-agents-are-here) |
| PACT "open-sourced today", co-built with Instinct, feeding the Sierra/Meta working group | **Not confirmed** — repo created 2026-10-01; no source links PACT to Sierra/Meta's protocol | — |

There is no spec for the Sierra/Meta protocol yet. PACT is a separate, days-old, single-vendor proposal. Its client isn't on npm and its reference provider is Next.js + Postgres.

**Name collision:** IETF `draft-valverde-oauth-pact-00` ("Private Agent Consent and Trust Profile": OAuth 2.1, CIBA, RFC 8693, Ed25519) is a different protocol from Decagon's PACT.

### PACT 1.0 technical surface (from docs/spec.md)

- **Discovery:** `https://{brandDomain}/.well-known/agent-card.json` is an A2A Agent Card, unauthenticated. It declares `HTTP+JSON` binding v1.0, the `paJwt` bearer scheme, and optionally `userDelegation` (oauth2 `deviceCode`, scopes, `oauth2MetadataUrl` per RFC 8414).
- **Agent identity (required profile):**
  - The personal agent self-signs a JWT (ES256 or RS256), with `exp − iat ≤ 300 s` and skew ≤ 30 s. Claims: `iss` (agent URL), `sub` (opaque per-user id), `aud` (provider-assigned).
  - The provider verifies it against the agent's JWKS.
  - Registration (issuer, jwksUri, audience) is out of band.
- **Consent (optional "Delegated" profile):**
  - Uses the RFC 8628 device grant; the client is the personal agent, authenticated by its JWT.
  - The user logs in on the brand's own login page, then approves scopes; the agent never sees credentials.
- **Delegation token:**
  - A provider-signed JWT (ES256/RS256) sent as `X-A2A-User-Delegation: Bearer …`. Claims: `iss`, `aud` (one brand), `sub` (brand-side user id), `client_id` (= agent `iss`), `scope`, `grant_id`. Lifetime ≤ 1 h, with a refresh token.
  - Scopes are brand-defined.
- **A2A usage:**
  - Only `message:send` is required. Text parts only. One `contextId` per (agent, user, brand). Calls are idempotent on `messageId`.
- **Step-up:** when a scope is missing, the provider returns `TASK_STATE_AUTH_REQUIRED` with `pact.missingScopes` and a new verification link.
- **Receipts:** every delegated reply carries a `pact.receipt` JWS (grantId, user, agent, brand, scopesUsed, actions with argsHash, timestamp).

## 2. Company OS today vs PACT

| PACT requirement | Company OS today | Gap |
|---|---|---|
| `/.well-known/agent-card.json` | None. `grep well-known src services/company-os-mcp-server/src` returns only a doc-comment false positive (`external_records.rs:18`). Contract endpoints exist but sit behind the transport bearer (`external_adapter.rs:3375`, `gateway.rs:1362`). OpenAPI in `company-os-sdk/openapi/` is static, not served. `PLUGIN_RING.md:127` lists an unbuilt `GET /api/company/capabilities`. | **Missing.** Needs an unauthenticated, per-company discovery route, which means an explicit bearer exemption at `http_ops.rs:195-204`. |
| Verify external agent JWT against its JWKS | No JWKS consumer or producer. Ed25519/ES256 keys in `event_signatures.rs` are per-principal attribution keys, not a registry of outside parties. | **Missing:** external-agent registry (issuer, jwksUri, audience), JWKS fetch and cache, ES256/RS256 verification. |
| OAuth AS with device grant for third-party clients | `cli_auth.rs` already implements the device grant (`urn:ietf:params:oauth:grant-type:device_code`, `:373`, 10-min TTL) and S256 PKCE with rotating refresh. It serves the first-party CLI only: fixed 7 scopes (`cli_auth.rs:19-27`), owner/admin device signature on approval, no client registration, no RFC 8414 metadata. | **Closest existing asset.** The flow shape matches PACT's. Missing pieces: client registration, RFC 8414 metadata, a consent page for third-party clients, a brand-defined scope set. |
| Delegation token (≤1 h, scoped, `grant_id`, refresh) | Run capability grants (`crates/company-os-run-capability`): Ed25519, `MAX_LIFETIME_SECONDS = 3600` (`:22`), `delegable: false` (`:595`), child grants capped by the parent. `company_delegations` carries `action_scope` plus expiry, and `on_behalf_of` is stamped from the grantor (`http_ops.rs:517-523`). | **Semantics exist, format differs.** Ed25519 isn't in PACT's ES256/RS256 set; no JWKS publication; no refresh. |
| `sub` = the brand's **customer** | No customer or end-user principal. Principals are `company_agent` and `human_membership` only (`migrations/20260930060000__human_cli_session_grants.sql:348-356`). Customers are CRM data rows (`customer_intake.rs`). The only guest-style session is the investor demo (`investor_demo.rs`). | **Biggest structural gap.** PACT's consenting user is the business's customer. Company OS's authority model has no such actor. Adding one touches the principal model, RLS, and the "humans are never grantors" invariant. |
| Customer chooses read-only vs write | Read vs write is decided by route method and principal kind (`http_ops.rs:395-402`, `:840-930`), not by OAuth scope. | Needs a customer-facing scope vocabulary (e.g. `orders:read`) mapped onto internal scopes. |
| A2A `message:send` endpoint (the "company's own agent") | None. Closest are the remote MCP bridge (`http-mcp-server.ts`, single static bearer `HSM_COMPANY_OS_REMOTE_MCP_TOKEN`, so no per-agent identity; tenant-pinned), the gateway inbound (`gateway.rs:281`), and `agent_channel.rs` (internal only). | **Missing.** The gateway inbound is the natural host, since it already models channels (telegram/slack/email/web). |
| Step-up on missing scope | Approval doorbell exists (`run_capability_actions.rs:285`, 24 h pending / 15 min grant), but deciders must be device-authorized company members. | Partial. The pattern fits, but the decider would be the customer, not a member. |
| Signed receipts per delegated action | Ed25519-signed event ledger, ledger checkpoints, and `approval_id`-bound MCP calls (`client.ts:70-100`). | **Strong fit.** Mostly a projection into PACT's JWS receipt format. |

## 3. Assessment

- **Fits well:** the governance core. It has short-lived non-delegable grants, `on_behalf_of` attribution, approval binding, outbound sends that always require approval (`gateway.rs:30-40`), and a signed audit trail. PACT's consent, scope and receipt model maps onto these concepts.
- **Doesn't exist:** everything at the edge. That means discovery, third-party client identity (JWKS), an OAuth AS for outside clients, a customer principal, and an inbound A2A endpoint.
- **Product question first:** PACT assumes Company OS is the *brand*, with external personal agents acting for its customers. Today Company OS is an internal operating system for a company's own agents and members. Building a PACT provider is a new product surface (a customer-facing agent channel), not an auth tweak. The customer principal decision drives the rest.
- **Timing:** the Sierra/Meta v0.1 spec is due later in October. Both protocols name OAuth plus website discovery, but nothing confirms PACT's specifics (A2A, device grant only, ES256/RS256 PA JWTs) will carry over. Anything built now should keep the protocol-specific layer thin.

## 4. If you do build (smallest useful slice, not started)

1. Add a new plugin-ring family `personal_agent` (`PLUGIN_RING.md` rules: Cargo feature in `full`, `families.rs` router pair, plugin-ring JSON entry).
2. Serve `GET /.well-known/agent-card.json` per company: identity profile only, unauthenticated, and generated from config rather than hand-written.
3. Add an external-agent registry table (issuer, jwks_uri, audience, status) and a PA-JWT verifier (ES256/RS256, 300 s cap, 30 s skew). Unknown issuers fail closed.
4. Add an A2A `message:send` route that hands off to the gateway inbound as a new `personal_agent` platform. Treat it as **guest** (no delegation), read-only, routed through the existing approval-gated outbound path.
5. Defer the Delegated profile (customer principal plus third-party device grant) until v0.1 lands and the customer-principal decision is made.

Steps 2–4 give a conformant PACT Identity-profile provider without touching the principal model.

## Sources not independently re-checked

The file:line references come from a read-only repo survey. I re-checked these this session: `cli_auth.rs:15-27`, `run-capability/src/lib.rs:22,595`, `PLUGIN_RING.md:127`, and the absence of `well-known` routes. The rest were not re-checked.
