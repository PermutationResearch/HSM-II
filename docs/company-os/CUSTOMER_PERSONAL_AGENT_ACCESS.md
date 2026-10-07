# Customer personal-agent access

A company's customer can let their own AI agent read the status of that
customer's requests. The customer consents through a one-time invitation from
the company. The agent never receives the customer's credentials or a company
principal.

This is the groundwork for the Sierra/Meta Personal Agent Protocol (announced
2026-10-06; no v0.1 specification yet) and for Decagon's PACT. It implements the
parts every proposal shares:

- discovery from the company's site;
- OAuth sessions;
- a consent the customer controls;
- read-only scope;
- revocation.

It does not yet implement agent-identity signatures (PACT "Trust"), A2A, or
guest sessions. Revisit those once v0.1 is published.

## Flow

1. **An owner or admin registers the agent app**. They give a name and
   exact-match redirect URIs, which must be https except for loopback hosts. This
   is done under *Workspace → Permissions → Customer personal agents*, or with
   `POST …/customer-agent/admin/clients`. Unknown clients are refused.
2. **An owner or admin creates an invitation** for one customer record. The link
   `<console>/oauth/<companyId>/invite#code=hsmci_…` is single-use, expires in at
   most 72 hours, and is shown once. Company OS does not send it; a person does.
3. **The customer opens the link.** The code travels in the URL fragment, so it
   never appears in server logs, and is then held in an HttpOnly cookie. The page
   tells the customer which address to give their agent.
4. **The agent starts OAuth.** The authorization code flow requires S256 PKCE.
   The agent sends the customer to `<console>/oauth/<companyId>/authorize`.
5. **The customer chooses Allow or Deny.**
   - Allow consumes the invitation, records the consent, and redirects with a
     single-use code that lasts five minutes.
   - Deny returns `error=access_denied`.
   - The page never redirects until the host has confirmed the client and its
     exact redirect URI.
6. **The agent exchanges the code** at `/api/oauth/<companyId>/token` for a
   one-hour access token (`hsmca_…`) and a rotating refresh token (`hsmcr_…`).
7. **The agent reads** `GET /api/customer-agent/<companyId>/v1/requests`. Only the
   consenting customer's requests and the state of their linked work are
   returned. Request bodies, evidence, intake metadata, and assignees are never
   returned.

## Discovery

| Document | URL |
|---|---|
| Authorization server (RFC 8414) | `/.well-known/oauth-authorization-server/oauth/<companyId>` |
| Protected resource (RFC 9728) | `/.well-known/oauth-protected-resource/api/customer-agent/<companyId>` |
| Remote MCP resource (RFC 9728) | `<mcp>/.well-known/oauth-protected-resource/mcp/customer` |

A 401 from a resource carries `WWW-Authenticate: Bearer resource_metadata="…"`,
so an agent can find the issuer from the 401 alone.

Set `NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN` to the Console's public origin. Without
it, the issuer falls back to the request origin, which is suitable for local
development only.

## Remote MCP

The remote MCP bridge can expose a separate, stateless endpoint at
`<path>/customer`, for example `/mcp/customer`. It has exactly one read-only tool,
`customer_request_status`. Enable it with both of these settings:

```bash
HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER=https://console.example/oauth/<companyId>
HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL=https://mcp.example
```

The issuer must name the company the bridge is bound to. The endpoint accepts
only customer-agent access tokens, and it verifies each one against the host on
every request. The operator bearer, principal token, and tool catalog are not
reachable from it.

## Security properties

- Customer-agent credentials are never company principals. They live in
  `company_customer_agent_tokens`, are sent to the host in their own
  `x-hsm-customer-agent-token` header, and are accepted only by
  `customer_agent_access::requests`. Tests prove they are refused as
  `x-hsm-principal-token`, and that a company principal is refused as a
  customer-agent token.
- Every secret is stored as a SHA-256 digest: invitation, code, access token, and
  refresh token. All four prefixes are in the ledger redaction list.
- All five tables are company-scoped with forced row-level security.
  Consents last at most 90 days, enforced by a database CHECK.
- Replaying a code revokes the tokens it issued. Reusing a rotated-away refresh
  token revokes the whole consent and writes a
  `customer_agent_refresh_reuse_detected` receipt.
- These actions write `governance_events` receipts:
  - client registration and revocation;
  - invitation issuance;
  - consent grant and revocation.
- Revocation paths:

  | Who | How |
  |---|---|
  | Company | *End access* on the consent, or revoke the client |
  | Agent | RFC 7009 revocation of its refresh token |
  | Customer | Ask the company. The customer self-service screen is not built yet. |

## Not built yet

- A customer self-service page for listing and ending their own connections.
- Write scopes, payments, notifications, and anything outside request status.
- Agent identity verification (signed requests, JWKS), A2A, and guest sessions.
- Deployment: the Console must be publicly reachable over https before outside
  agents can use any of this.
