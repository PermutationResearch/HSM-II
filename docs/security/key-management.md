# Key Management Runbook

**Status:** Documents current state and the supported paths for production
key handling. Until a customer pays for hosted, the recommended posture is
self-hosted with a KMS-sourced master key.

See the [Company OS system threat and abuse model](company-os-threat-model.md)
for the cross-boundary asset, attacker, abuse, residual-risk, and release-gate
context around this runbook.

## What's protected and how

| Asset | At rest | In flight | Master key source |
|-------|---------|-----------|-------------------|
| Per-company API credentials (OpenAI / Anthropic / etc.) | Context-bound AES-256-GCM `enc:v2` envelopes | TLS (operator-provided) | `HSM_COMPANY_CREDENTIALS_KEY` |
| LLM provider keys (server-wide) | env vars | provider TLS | shell env / orchestrator secret manager |
| Postgres credentials | env (`HSM_COMPANY_OS_DATABASE_URL`) | TLS when `sslmode=require` | shell env / orchestrator |
| JWT signing key (when company-os JWT enabled) | env (`JWT_SECRET`) | n/a | shell env / orchestrator |
| OpenAI v1 passthrough tokens | env (`HSM_OPENAI_PASSTHROUGH_TOKENS`) | TLS | shell env / orchestrator |
| Daemon-to-console tokens | not yet enforced — pending | TLS | TBD |

## Master-key sourcing (the part that matters)

The per-company credential encryption key is the most sensitive value in the
system: if it leaks, **every workspace's stored API key is recoverable**.

### Implemented source

Set `HSM_COMPANY_CREDENTIALS_KEY=base64:<32-byte-key>` and optionally
`HSM_COMPANY_CREDENTIALS_KEY_ID=<stable-key-id>`. New writes carry the key ID
and bind AES-GCM associated data to company ID, stable object identity, and
field purpose. Old rotation keys can be supplied as
`HSM_COMPANY_CREDENTIALS_KEY_<SANITIZED_OLD_KEY_ID>` while the authenticated
rewrap operation migrates rows to the current key.

Production deployments should inject these environment values from their
orchestrator's KMS/secret-manager integration. The application does not yet
contain a native AWS KMS or Vault client; prior versions of this runbook
described those adapters as if they were implemented.

### Not acceptable

- ❌ **Hard-coded in the binary** — would let any binary copy decrypt every
  customer's credentials.
- ❌ **Stored in Postgres** — circular; if the database is exfiltrated, the
  key is too.
- ❌ **Stored on the same disk as the database** — same blast radius as above.

## Blast radius matrix

| If this leaks | Impact | Mitigation today | Mitigation pending |
|---------------|--------|------------------|-------------------|
| Master encryption key | Every stored customer API key recoverable | Use KMS source; rotate on suspicion | Per-tenant data keys derived from master + tenant_id (HKDF) — limits one-tenant compromise |
| `JWT_SECRET` | All session tokens forgeable | Rotate; all sessions become invalid | Short-lived tokens (≤ 1h) with refresh tokens stored encrypted |
| `HSM_OPENAI_PASSTHROUGH_TOKENS` | Free LLM proxy for whoever has the token | Per-token revocation by removing from env | DB-backed per-workspace tokens with one-shot revoke |
| Postgres credentials | Full row access (until RLS enforced) | TLS-only Postgres + IP allow-list | Phase 2 of [multi-tenancy-rls.md](multi-tenancy-rls.md) |
| `OPENROUTER_API_KEY` / `ANTHROPIC_API_KEY` | Provider charges + rate-limit on operator's account | Per-key spend caps in provider dashboard | Tenant-scoped provider keys (already supported via `company_credentials`; not all callers wired) |

## Rotation playbook

**Cadence:** quarterly minimum, immediately on any of the suspicion triggers.

**Suspicion triggers** (rotate immediately):

- Unexplained `governance_events` rows showing `subject_type = 'credential'`
- Provider dashboard shows traffic from an unexpected source IP
- Outgoing alert from KMS / Vault on unusual `Decrypt` patterns
- Departure of an engineer who had read access to production env

**Rotation steps (master key):**

1. Generate a new key in KMS: `aws kms create-key --description "hsm-master-$(date +%Y%m)"`
2. Keep the old key available as `HSM_COMPANY_CREDENTIALS_KEY_<OLD_ID>`, then
   deploy the new `HSM_COMPANY_CREDENTIALS_KEY` and `HSM_COMPANY_CREDENTIALS_KEY_ID`.
3. Call the authenticated owner/admin `POST .../credentials/rewrap` endpoint.
4. Verify the operation reports no failures, then remove the old-key env and deploy.
5. Schedule the old KMS key for deletion (30-day waiting period)

**Rotation steps (provider keys):**

1. Generate a new provider key in their dashboard
2. Update via `PUT /api/company/companies/:id/credentials` (provider_key,
   secret_value)
3. Confirm with `GET /api/company/companies/:id/credentials` — the masked
   preview should reflect the new key
4. Revoke the old key in the provider dashboard

**Rotation steps (`HSM_OPENAI_PASSTHROUGH_TOKENS`):**

1. Generate a new token: `openssl rand -base64 32 | tr -d /+= | head -c 48`
2. Deploy hsm_console with **both** old and new tokens in the env (comma-separated)
3. Update every client to use the new token
4. Deploy hsm_console with only the new token

## Auditing access

Every credential mutation lands in `governance_events`:

```sql
SELECT created_at, actor, action, payload->>'provider_key' AS key
FROM governance_events
WHERE subject_type = 'credential'
ORDER BY created_at DESC
LIMIT 50;
```

Add this query to your dashboard. An unexpected row is the highest-priority
investigation a Company OS operator can encounter.

## Known gaps (follow-up tasks)

These are real and worth a maintainer's attention:

1. **No native KMS/Vault adapter exists yet.** Production key injection still
   depends on the deployment orchestrator's secret integration.

2. **No per-tenant data keys.** The same master key encrypts every workspace's
   secrets. Compromise of the master key compromises all tenants. HKDF-derived
   per-tenant keys with the master as input is a one-week task and is the
   right enterprise posture.

3. **No envelope-encryption story for `recorded_fixtures`.** Eval-pack
   fixtures are stored unencrypted in `company_eval_packs.recorded_fixtures`.
   For most workloads that's fine (prompts and synthetic responses), but a
   fixture set that exercised real customer prompts would leak. Document the
   "don't put real customer data in fixtures" rule explicitly in the pack
   creation flow.

4. **TLS-to-Postgres is not enforced.** `sslmode=disable` is accepted by the
   connection URL parser. Add a startup check that refuses to boot in
   production (`APP_ENV=production`) when the URL is sslmode=disable.

## Compliance posture summary

After implementing items 1–5 above, the runbook supports:

- **SOC 2 Type II** — controls for encryption at rest (AES-256-GCM with
  KMS-sourced keys), encryption in transit (TLS for all connections), key
  rotation (documented quarterly cadence with audit log), and access logging
  (`governance_events`).
- **HIPAA** — additional BAA required with cloud KMS provider; PHI handling
  rules need separate per-tenant data keys (item 2 above).
- **GDPR / right-to-erasure** — not supported by these items alone. The
  company-delete cascade removes per-tenant database rows, but database
  cascade deletion is not full erasure: derived stores, logs, object storage,
  provider copies, exports, and backups need their own proven erasure path.
  See the erasure requirements in
  [the data lifecycle inventory](company-os-data-lifecycle.md) and
  [the threat model](company-os-threat-model.md).

The runbook itself is a SOC 2 artifact. Update it whenever any of the above
changes.


## Mutation authority defaults (tbh.1, 2026-08-05)

Local Company OS operation is fail-closed by default:

- **`enforce_delegation` defaults to ON.** An `unscoped_bearer` governance
  context is not mutation authority anywhere. A principal needs a scoped
  delegation (`company_delegations` row for the route's governance scope)
  reached through its principal token.
- **`require_principal_token` defaults to ON.** Tokenless local calls stopped
  being mutation authority (`insecure_no_auth` removal).
- **The recovery path is explicit and attributable.** A company may opt out via
  `companies.metadata->work_package_policy->{enforce_delegation,require_principal_token}`,
  or the environment may via `HSM_WORK_PACKAGE_ENFORCE_DELEGATION` /
  `HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN`. Resolution is visible in
  `PolicySetting::source` — `"company_metadata"` or `"environment"`, never
  `"default"` — so a weakened posture is always attributable to a recorded
  decision, not ambience.
- **Read paths are unaffected.** Routes classified `read_only_operation` in
  `config/company-os-mutation-auth-classifications.json` never demanded
  mutation authority and still do not; the transport bearer continues to gate
  transport for every `/api/company/*` route.
- **Launch identity.** Daemon lifecycle authenticates on per-identity service
  credentials (`hsm_daemon_credential`); registration, heartbeat, and
  deregistration each write a `governance_events` receipt whose actor is
  derived from the credential, never the request body. Missing, foreign,
  expired, revoked, and identity-mismatched credentials fail closed
  (`daemon_auth` test suite).
