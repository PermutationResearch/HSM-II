# Customer principal: design proposal

Date: 2026-10-06. Status: **draft for decision**. No code or migrations written.
Context: [personal-agent-protocol-pact-gap-analysis-2026-10-06.md](personal-agent-protocol-pact-gap-analysis-2026-10-06.md).
The PACT Delegated profile, any third-party sign-in, and any "company's own agent" serving customers all depend on this decision.

## 1. Problem

Company OS knows three kinds of actor:

- `company_agent` / `agent_binding` (agents);
- `human_membership` (owner/admin/member/viewer staff, `company_human_memberships.role`, `migrations/20260831030000…:53`);
- platform/run-grant authority.

A customer exists only as a data row, `company_customers` (`migrations/20260610120000__customer_intake.sql:4`). It has `email`, which is non-unique, and `status IN (active, prospect, churned, archived)`.

PACT, and almost certainly the Sierra/Meta protocol, needs a fourth kind of actor: **the business's customer**. That actor:

1. authenticates at the brand (the outside agent never sees credentials);
2. consents to an outside agent acting for them with specific scopes;
3. becomes the `sub` that every delegated call is attributed to.

## 2. Design principle: a separate authority plane

A customer does not hold company authority. A customer has **resource-owner authority over their own records and nothing else**. These are different axes, so the design keeps them in separate tables, tokens and scope namespaces. The company plane never learns that customers exist.

Today's constraints already enforce this for free, and the design relies on that rather than loosening them:

- **Tokens:** active principal tokens must be `company_agent`/`agent_binding`, or a device-authorized `human_membership` (`migrations/20260831030000…:165-172`). A customer token can't live in `company_principal_tokens`, so `resolve_principal_tx` never sees one. Every existing governed route therefore rejects customer credentials with no code change.
- **Delegations:** active delegations allow only agent grantors, plus the single human CLI-root exception (`migrations/20260930060000__human_cli_session_grants.sql:1-31`, CHECK at :37+). Customers therefore cannot appear in `company_delegations`, and "humans are never grantors" stays true as written.
- **Scope projection:** `verified_turn_context_from_governance` (`src/company_os/http_ops.rs:456-535`) only ever grants `company_os:*` known scopes. Customer scopes live in a separate `customer:` namespace and are never added to `known_scopes()`.

**The rule this design adds:** no migration in this program may widen `principal_kind`, `grantor_kind` or `grantee_kind` CHECKs on existing tables. A change that needs to is out of scope by definition.

## 3. Data model (new tables only)

All new tables have `FORCE ROW LEVEL SECURITY` from their creating migration. That's safe because every path that touches them is new. The enable-before-wiring trap applies only to existing tables (see memory `project-rls-tenancy-posture`).

| Table | Purpose | Key constraints |
|---|---|---|
| `company_customer_accounts` | Login identity of one customer at one company (brand-scoped, matching PACT's one-brand `aud`) | `company_id`, `customer_id → company_customers(id)` UNIQUE, `email_normalized`, UNIQUE `(company_id, email_normalized)`, `status IN (pending, active, suspended, closed)`, `created_via` |
| `customer_auth_challenges` | One-time login codes (email OTP in the first slice) | hashed code, `expires_at` ≤ 10 min, attempts counter, single-use |
| `customer_sessions` | Customer's own session at the brand (used on the consent page) | hashed opaque token, `hsmc_` prefix (added to `REDACT_VALUE_PREFIXES`), ≤ 1 h idle / 24 h absolute |
| `external_agents` | Registered outside agents (PACT `iss`, `jwks_uri`, `aud`) | `status IN (pending, active, blocked)`, per company. Unknown issuer → 401 |
| `customer_agent_grants` | Consent: customer X lets agent Y act with scopes S | `customer_account_id`, `external_agent_id`, `scopes text[]` ⊂ customer catalog, `expires_at`, `revoked_at`, `grant_id` |
| `customer_agent_tokens` | Delegation token and refresh token rows (hash + `jti`); the wire format is a JWT, but **the DB row is checked on every request** | `grant_id` FK, `purpose IN (access, refresh)`, access ≤ 1 h |
| `customer_plane_events` | Append-only audit of every customer-plane action, the source for PACT receipts | append-only trigger (same pattern as the existing event ledgers) |

Tenant binding uses a second GUC beside `app_current_company_id()`: `app_current_customer_account_id()`. Policies are `company_id = app_current_company_id() AND customer_account_id = app_current_customer_account_id()`.

**Reading existing tables:** `company_customers` and `customer_requests` have no RLS and must not get it in this program (that's the trap). The customer plane reads them only through `SECURITY DEFINER` functions named `customer_plane_*`. Each function reads both GUCs and filters by `customer_id`; there's no table grant.

## 4. Customer scope catalog

This is a fixed, server-owned list. Each scope maps to exactly one handler, and that handler takes `customer_id` from the verified context and **never from request parameters**.

| Scope | Allows | Backed by |
|---|---|---|
| `customer:profile:read` | Own name, email, organization | `company_customers` row |
| `customer:requests:read` | Own `customer_requests` and their status | `customer_requests WHERE customer_id = ctx` |
| `customer:requests:create` | File a new request (support, bug, feature, sales…) | insert with `source = 'personal_agent'`, `created_by = 'customer:<account>'`, then the existing intake / promote-task path |
| `customer:messages:send` | Send a message into the company's inbound channel | gateway inbound as platform `personal_agent` |

Customer **write power is deliberately limited to "file a request" or "send a message"**. Anything that changes company state (refunds, order changes, scheduling) becomes a request handled by staff or company agents through the existing governed, approval-gated paths. That keeps prompt injection from an outside agent from ever reaching a mutating tool directly. Richer scopes (`customer:orders:cancel`) are added one at a time later, each as its own reviewed handler.

The read-only vs write choice from the Sierra/Meta principles maps onto this directly: the consent page lists `:read` scopes and `:create`/`:send` scopes separately, and nothing is pre-checked.

## 5. Flows

**A. Customer login at the brand (first slice: email one-time code)**

1. The customer enters an email.
2. If an active or prospect `company_customers` row matches, send a 6-digit code to **that stored address**, never to an address supplied in the request.
3. A correct code creates or activates the `company_customer_accounts` row and a `customer_sessions` row.
4. If no row matches, the response is the same "check your email" message and no account is created, so the endpoint doesn't reveal which emails are customers.
5. If more than one row matches, fail closed: no account, plus a staff-visible event.

Sending the code goes through the existing outbound transport but as a **system** send. It isn't a customer-requested send, so it doesn't need approval. Rate limits apply per email, per IP and per company.

**B. Agent consent (PACT Delegated, RFC 8628)**

1. The agent proves its identity with a PA-JWT (ES256/RS256, ≤ 300 s), checked against an `external_agents` row and its JWKS.
2. The agent requests a device code for scopes S.
3. The customer opens the verification page, logs in (flow A), and sees the agent name, issuer and the scopes split into read and write.
4. On approval, a `customer_agent_grants` row is created, and access and refresh tokens are issued.

The consent page is a new Console route **outside** the operator login gate. It serves only customer-plane pages and is on its own path prefix.

**C. Delegated call**

The request carries the PA-JWT and `X-A2A-User-Delegation`. The server then:

1. verifies both;
2. loads the token row, then the grant row, then the account, all `active` and unexpired;
3. sets both GUCs;
4. checks the handler's scope is in the grant (if not, returns `AUTH_REQUIRED` + `missingScopes`);
5. runs the handler;
6. appends to `customer_plane_events`;
7. returns a receipt signed with the provider key.

**D. Revocation**

These actions revoke all of that customer's grants and tokens in one transaction:

- the customer revokes from the consent page;
- staff close or suspend the account;
- `company_customers.status` becomes `archived` or `churned`;
- the agent is marked `blocked`.

Resolution also re-checks every link on each request, so a missed revocation fails closed. This is the same layering as the CLI session root (`human_cli_session_grants.sql:20-28`).

## 6. Invariants (each needs a test that goes red without its guard)

1. A customer token presented to any existing `company_os` route gets 401/403.
2. No customer-plane handler accepts `customer_id`, `company_id` or `customer_account_id` from the request body or query.
3. A grant cannot hold a scope outside the customer catalog, and the catalog never intersects `known_scopes()`.
4. Customer A's token cannot read customer B's records in the same company, and RLS returns zero rows even when the handler filter is removed.
5. A revoked grant, closed account, archived CRM row or blocked agent all fail the next request.
6. The login endpoint's response and timing don't reveal whether an email is a customer.
7. `customer_plane_events` rows can't be updated or deleted by the runtime role.
8. A per-company customer-plane switch, **default OFF**, makes every customer-plane route return 404 when off. The existing kill switch misses chat, so don't rely on it.

## 7. Where it lives

- **Plugin-ring family:** `customer_plane`, a Cargo feature listed in `full`. It gets an entry in `config/company-os-plugin-ring.v1.json` and a router pair in `src/company_os/http_api/families.rs` (rules: `docs/company-os/PLUGIN_RING.md`).
- **Bearer exemption:** the customer-plane routes need an explicit transport-bearer exemption at `http_ops.rs:195-204`. That exemption is the single most security-sensitive line in the program and should get its own review.
- **Optional, strongest isolation:** run a separate DB login role `hsm_customer_plane` with EXECUTE on `customer_plane_*` functions only. That needs a sixth lane URL in the startup contract (memory: lane isolation needs all five URLs today). It's worth doing before any public deploy, not for the first local slice.

## 8. Decisions needed from you

1. **Who can get an account?** I recommend only existing CRM customers (`active`/`prospect`), with no self-signup. Self-signup creates `company_customers` rows from the internet, which brings spam, account-creation abuse, and a moderation queue.
2. **How do customers authenticate?** I recommend email one-time codes first and passkeys next; `webauthn_api.rs` already exists. Federating to the company's own login (OIDC) is the right long-term answer for real brands but needs per-company IdP config. Defer it.
3. **First write scope.** I recommend `customer:requests:create` only. Add `customer:messages:send` once the inbound gateway lane is built.
4. **Guest (unauthenticated) sessions.** PACT and Sierra/Meta allow them. I recommend allowing only public, read-only company information, with no customer records. A guest request is filed as unverified, with no customer link.
5. **Retention and privacy.** Grants, consent events and receipts are personal data about customers. Under Québec's Law 25 and PIPEDA, retention periods and access/deletion handling need an owner. This design doesn't settle that, and I'm not giving legal advice.

## 9. Phasing (each slice independently shippable and testable)

1. Tables, GUCs, `customer_plane_*` read functions, the feature-flag family and the per-company switch. Invariant tests 1-4 and 7 against a scratch DB, using the port-5499 test cluster, never 5432.
2. Email one-time-code login and customer sessions. The consent-less "my requests" page proves the plane works end to end with a human before any agent exists.
3. External-agent registry, PA-JWT verifier (includes PACT's Identity profile), and the agent-card discovery page.
4. Device grant, consent page, delegation tokens, receipts. This completes PACT Delegated.
5. Revisit against the Sierra/Meta v0.1 spec before anything is exposed publicly.

Before writing any migration, check existing migration versions. There's a known duplicate, `20261001100000`.

## Evidence used

Read this session: `migrations/20260831030000__human_company_membership_device_authorization.sql` (tables :7-138, token CHECK :165-172), `migrations/20260930060000__human_cli_session_grants.sql:1-60`, `migrations/20260610120000__customer_intake.sql:1-60`, `src/company_os/http_ops.rs:440-540`, `src/company_os/cli_auth.rs:15-27`. Other line references come from the earlier read-only survey and were not re-checked.
