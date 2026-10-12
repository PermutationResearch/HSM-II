# Remote MCP OAuth and client metadata

The Company OS Streamable HTTP MCP bridge supports two mutually exclusive inbound authentication modes. The existing `HSM_COMPANY_OS_REMOTE_MCP_TOKEN` remains available for clients with a pre-shared bearer. OAuth mode validates authorization-server-issued JWT access tokens. The local `stdio` server continues to use its CLI-bound credentials.

## OAuth resource-server mode

Configure the bridge behind an HTTPS reverse proxy. Set the resource URL to the exact public MCP endpoint, including its path:

```sh
HSM_COMPANY_OS_REMOTE_MCP_OAUTH_ISSUER=https://auth.example.org \
HSM_COMPANY_OS_REMOTE_MCP_OAUTH_JWKS_URI=https://auth.example.org/.well-known/jwks.json \
HSM_COMPANY_OS_REMOTE_MCP_RESOURCE=https://mcp.example.org/mcp \
HSM_COMPANY_ID=<company-uuid> \
HSM_COMPANY_PRINCIPAL_TOKEN=<server-held-principal-token> \
HSM_COMPANY_PRINCIPAL_COMPANY_ID=<company-uuid> \
npm --prefix services/company-os-mcp-server run start:http
```

Do not set `HSM_COMPANY_OS_REMOTE_MCP_TOKEN` in OAuth mode. The bridge refuses startup when both modes, or neither mode, are configured. The configured issuer and JWKS URL must be trusted HTTPS endpoints; the resource URL must be HTTPS and its path must equal `HSM_COMPANY_OS_REMOTE_MCP_PATH` (default `/mcp`). The server-held Company OS principal remains bound to one company and is never sent to the MCP client.

The authorization server must issue signed RS256, ES256, or EdDSA JWT access tokens with `iss` equal to the configured issuer, `aud` containing the exact resource URL, a live `exp`, nonempty `sub` and `client_id`, `company_id` equal to the configured company, and a space-delimited `scope` containing `company_os:mcp:read`. Mutating tools additionally require `company_os:mcp:write`, the explicit remote tool allowlist and mutation opt-in, and the existing Company OS approval checks. The MCP session is bound to the token's issuer, subject, and client ID, so another authorized client or user cannot reuse its session ID. A refreshed token for the same identity can continue that session.

The bridge serves protected-resource metadata at `/.well-known/oauth-protected-resource` and `/.well-known/oauth-protected-resource/mcp` (or the configured MCP path). An unauthenticated MCP request receives a `WWW-Authenticate` challenge pointing at the path-specific metadata. The advertised authorization server handles user authorization, PKCE, consent, token issuance, and client registration. **The MCP bridge is a resource server, not an authorization server.** It never treats a Client ID Metadata Document as an access token.

## Zeron client identity

When `HSM_COMPANY_OS_ZERON_OAUTH_REDIRECT_URI` is configured, the same public host serves `GET /oauth/zeron-company-os.json`. Its `client_id` is the full HTTPS URL derived from `HSM_COMPANY_OS_REMOTE_MCP_RESOURCE`, for example `https://mcp.example.org/oauth/zeron-company-os.json`. This keeps the document under the operator's own MCP origin; no third-party brand or unverified domain is hardcoded. The redirect URI must be loopback HTTP or same-host HTTPS, and must exactly match the callback implemented by the eventual Zeron remote MCP client. Until that callback is implemented and configured, the document is not advertised.

Use an authorization server that advertises `client_id_metadata_document_supported: true` and accepts this document as a public OAuth client. Its document contains the client ID, name, exact redirect URI, authorization-code grant, and `token_endpoint_auth_method: none`. The client still needs authorization code with PKCE and must send `resource=https://mcp.example.org/mcp` on authorization and token requests. If the authorization server does not support CIMD, use a pre-registered client ID or its supported legacy registration path. No particular public hostname is claimed active by this repository; configure the HTTPS origin before distributing the URL.
