# Plan: public Company OS remote MCP (OAuth mode) for the Grok marketplace

Date: 2026-10-14. Status: plan only. Nothing is deployed, configured or submitted.

## What exists today (read from the repo)

- `services/company-os-mcp-server/src/http-mcp-server.ts` serves Streamable HTTP at `/mcp` (default `127.0.0.1:3850`). It has three auth modes:
  1. Shared bearer token (`HSM_COMPANY_OS_REMOTE_MCP_TOKEN`).
  2. OAuth resource server (`..._OAUTH_ISSUER`, `..._OAUTH_JWKS_URI`, `..._RESOURCE`). It serves RFC 9728 metadata at `/.well-known/oauth-protected-resource/mcp`. It is not an authorization server.
  3. `HSM_COMPANY_OS_REMOTE_MCP_AUTH_MODE=company_os`. This starts `outside-agent-server.ts`, which is a full authorization server (DCR at `/oauth/register`, S256 PKCE, consent in the Console). It serves the desktop-chat tools, not the task/memory tools.
- `src/remote-mcp-oauth.ts` accepts a JWT only if all of these hold:
  - It is signed with RS256, ES256 or EdDSA.
  - `iss` equals the configured issuer.
  - `aud` contains the exact resource URL.
  - It carries an integer `exp`.
  - It carries non-empty `sub` and **`client_id`** claims.
  - It carries an **un-namespaced `company_id`** equal to `HSM_COMPANY_ID`.
  - Its `scope` string includes `company_os:mcp:read`.
- The default remote tool allowlist is read-only. Write tools need `HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1` and are always in `bound` approval mode.
- **One bridge equals one company.** It has a single `HSM_COMPANY_ID` and one server-held principal.
- `deploy/company-os/fly.toml` covers only the Rust API (`hsm_console`). It uses a placeholder app name and has never been deployed. There is no Fly config for the bridge or Postgres. `tailscale` is installed and the Mac is on the tailnet. `flyctl` and `cloudflared` are not installed.

## What the marketplace and clients need (subagent research, cited sources)

- **Grok Bot:** the official docs say only "enter URL, complete any required authentication". They don't document DCR, CIMD, client IDs or redirect URIs. One unofficial guide says there's no field for a static OAuth client ID, which suggests Grok Bot relies on DCR or CIMD. Only a live test will settle this.
- **Cursor:** supports DCR and static client credentials. CIMD has no timeline. Redirect URIs are `https://www.cursor.com/agents/mcp/oauth/callback` and `http://localhost:8787/callback`.
- **MCP spec 2025-11-25:** clients try pre-registered credentials first, then CIMD, then DCR. The authorization server must publish RFC 8414 or OIDC metadata including `code_challenge_methods_supported`. Clients send RFC 8707 `resource`.
- **Recommended authorization server: Auth0.** It is the only one whose docs cover all of DCR, CIMD, mapping `resource` to `aud`, a custom claim via Actions, and custom scopes. Runner-up: WorkOS AuthKit, but its custom-scope support isn't documented.

## Decision needed first: who is the listing for?

The bridge is single-tenant, so a marketplace listing could only ever connect to **one** company: whichever one the deployment is bound to. Any other Grok user who installs it gets a 401, because their token's `company_id` won't match.

- **A. Demo listing (recommended for now).** Deploy against a separate demo company with seeded data. Reviewers and prospects get a demo login. Real company data never sits behind a public URL.
- **B. Real multi-tenant product.** Each OAuth user's token carries their own company, and the bridge picks a per-company principal. This is a design and code change, because the server-held principal is currently a single env var. Do it after A is accepted.

## Second decision: which authorization server

- **Auth0** (recommended). It's off-the-shelf and offers DCR, which Cursor needs and Grok Bot probably needs. Known gaps against our verifier, to confirm with a real token:
  - Auth0 access tokens identify the client in `azp`. The verifier requires `client_id`.
  - Auth0 docs show custom claims as namespaced. The verifier reads the bare `company_id`.
  - DCR clients are "third-party" apps. They need default API permissions, and DCR is open registration once enabled.
- **Reuse the `company_os` mode's own authorization server** for the main bridge. This needs no third-party account, and consent stays with Company OS humans and devices. It means refactoring `outside-agent-server.ts` so its authorization server can front `startCompanyOsRemoteMcpHttpServer`. That is more code but gives fewer external dependencies.

## Steps

Each step needs your go-ahead before anything outward-facing happens.

1. **Choose a domain and accounts.** You choose the domain and DNS records (for example `mcp.<your-domain>`), create the Auth0 tenant (I can't create accounts), and create the Fly account if you pick step 4's host.
2. **Live probe (about one session, no deploy).**
   - Run the bridge in OAuth mode against an Auth0 dev tenant, with read-only tools and a throwaway demo company.
   - Expose it temporarily with Tailscale Funnel. Read the official Funnel docs before configuring it.
   - Add the URL in Grok Bot ("Connect an app") and in Cursor.
   - Record whether each client calls DCR, which redirect URI it uses, and the exact token claims Auth0 issues.
   - Turn Funnel off afterwards.
   - This answers the open Grok Bot auth question before anything else is built.
3. **Close the verifier gaps found in step 2.** For example, accept `azp` when `client_id` is absent, or read a configured claim name for `company_id`. Write the tests in `src/http-mcp-server.test.ts` first and show they fail without the fix. Gate: `npm --prefix services/company-os-mcp-server test` and `typecheck`.
4. **Host the demo stack.** A laptop tunnel isn't good enough for marketplace review, since it goes down when the Mac sleeps.
   - Target: Fly.io with three apps: the API (reusing `deploy/company-os/fly.toml` with a real app name), Postgres, and the bridge. The bridge gets a new small Node Dockerfile and runs `npm run start:http`.
   - Set `HSM_COMPANY_OS_REMOTE_MCP_HOST=0.0.0.0` and `ALLOWED_HOSTS=mcp.<domain>`.
   - Images build on Fly's remote builder, because this Mac has about 1.3 GiB free and can't build the Rust image.
   - Fetch the official Fly docs (Postgres, secrets, certs, private networking) before writing any config.
   - The API should be reachable only over Fly's private network. Only the bridge is public.
   - Secrets go in `fly secrets`, never in the repo: the principal token, plus issuer and JWKS (which aren't secret).
5. **Smoke test the public URL.**
   - An unauthenticated `POST /mcp` returns 401 with a `WWW-Authenticate` header pointing at `resource_metadata`.
   - The metadata JSON is correct.
   - A token with the wrong `company_id` or `aud` gets 401.
   - Through Grok Bot and Cursor: `company_os_health`, `company_os_list_tasks` and `company_os_search_memory` succeed, and a write tool is refused.
6. **Submit the form.** Fill it in the browser pane. Testing instructions use the demo login. I'll check with you before clicking Submit, which also accepts xAI's Publisher Terms. Ask xAI in the description which registration method Grok Bot uses, if step 2 left it unclear.

## Step 2 probe: state and Auth0 tenant checklist

Done so far:
- Fixture demo company `f7a33749-14e2-4571-ba2a-2b4a0855612a` ("Grok Probe Demo Co", `lifecycle=fixture`) has 3 seeded tasks.
  - Its owner token is in `~/.hsmii/grok-probe/bridge.env` (mode 0600). It expires 2026-11-14.
  - Memory seeding failed with `permission denied for table company_principal_tokens`. This is a live API bug, logged as a papercut.
- Bridge launcher: `grok-probe-bridge.sh <tenant-domain>` (session scratchpad). It is read-only, bound to `127.0.0.1:3850`, with resource `https://arnauds-macbook-air.tailef449a.ts.net/mcp`.
  - Locally verified: unauthenticated and forged-bearer requests get 401 with `WWW-Authenticate: Bearer resource_metadata=".../.well-known/oauth-protected-resource/mcp"`, and the metadata JSON is correct.
- Funnel: port 8443 is already funnelled to `:3991` and must stay untouched. The probe uses port 443.
  - On: `tailscale funnel --bg --https=443 http://127.0.0.1:3850`
  - Off: `tailscale funnel --https=443 http://127.0.0.1:3850 off`
  - Never run `tailscale funnel reset` or `tailscale serve reset`.

Auth0 tenant settings (sources: auth0.com/ai/docs/mcp/*, auth0.com/docs/secure/tokens/access-tokens/access-token-profiles):
1. **Settings → Advanced:**
   - Turn on **Dynamic Client Registration**, **Resource Parameter Compatibility Profile** and **Include Issuer in Authorization Responses**.
   - If the tenant offers a DCR security mode, use *strict*. Permissive mode silently drops API scopes.
2. **Applications → APIs → Create API:**
   - Identifier: `https://arnauds-macbook-air.tailef449a.ts.net/mcp`. It must be exact and can't be changed later.
   - Signing: RS256.
   - Then **Access Token Settings → profile = RFC 9068**. Only that profile emits the `client_id` claim the bridge requires; the Auth0 profile emits `azp` instead.
3. **That API → Permissions:** add `company_os:mcp:read`. Leave `company_os:mcp:write` out for the probe.
4. **That API → Settings → Default Permissions for Third-Party Applications:** choose **Authorized** under user-delegated access and select `company_os:mcp:read`. Without this, DCR clients get no access.
5. **Authentication → Database → Username-Password-Authentication:**
   - Make it a domain-level connection: `auth0 api patch connections/<ID> '{"is_domain_connection":true}'`.
   - Create one test user.
6. **Actions → Library → Build custom (post-login) → deploy → add to the Login trigger:**
   ```js
   exports.onExecutePostLogin = async (event, api) => {
     if (event.resource_server?.identifier === 'https://arnauds-macbook-air.tailef449a.ts.net/mcp') {
       api.accessToken.setCustomClaim('company_id', 'f7a33749-14e2-4571-ba2a-2b4a0855612a');
     }
   };
   ```
   Auth0 docs leave open whether a non-namespaced claim survives on a custom-API token. The probe checks this: if `company_id` is missing, the bridge returns 401 and step 3 adds a configurable claim name.

What the probe records, for each client (Grok Bot, Cursor):
- whether it registers via DCR;
- its redirect URI;
- whether `resource` is sent;
- the decoded token claims;
- `tools/list` output, and whether `company_os_list_tasks` returns the three seeded tasks.

## Risks

- **Grok Bot supports neither DCR nor CIMD** (only headers). Then OAuth mode can't serve it. Fall back to shared-token mode for the Grok listing (a per-reviewer token in the testing instructions) and keep OAuth for Cursor.
- **Real data behind the public URL.** Never bind the public bridge to the real company. Use the demo company only (option A).
- **Open DCR on Auth0** lets anyone register a client. Tokens still need a user who has consented and the right `company_id`. Watch Auth0's rate limits and logs.
