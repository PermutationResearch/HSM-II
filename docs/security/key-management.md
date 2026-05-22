# Key Management Runbook

**Status:** Documents current state and the supported paths for production
key handling. Until a customer pays for hosted, the recommended posture is
self-hosted with a KMS-sourced master key.

## What's protected and how

| Asset | At rest | In flight | Master key source |
|-------|---------|-----------|-------------------|
| Per-company API credentials (OpenAI / Anthropic / etc.) | AES-256-GCM in `company_credentials.secret_value` | TLS (operator-provided) | `HSM_CREDENTIAL_MASTER_KEY` env or KMS adapter (below) |
| LLM provider keys (server-wide) | env vars | provider TLS | shell env / orchestrator secret manager |
| Postgres credentials | env (`HSM_COMPANY_OS_DATABASE_URL`) | TLS when `sslmode=require` | shell env / orchestrator |
| JWT signing key (when company-os JWT enabled) | env (`JWT_SECRET`) | n/a | shell env / orchestrator |
| OpenAI v1 passthrough tokens | env (`HSM_OPENAI_PASSTHROUGH_TOKENS`) | TLS | shell env / orchestrator |
| Daemon-to-console tokens | not yet enforced — pending | TLS | TBD |

## Master-key sourcing (the part that matters)

The per-company credential encryption key is the most sensitive value in the
system: if it leaks, **every workspace's stored API key is recoverable**.

### Acceptable sources (production)

1. **AWS KMS** — Set `HSM_CREDENTIAL_MASTER_KEY_KMS_KEY_ID=arn:aws:kms:…` and
   the Rust process pulls the data key per-process at startup. No master
   material ever lives on disk. ✅ Recommended for production.

2. **HashiCorp Vault** — Set `HSM_CREDENTIAL_MASTER_KEY_VAULT_PATH=secret/data/hsm/master`
   plus `VAULT_ADDR` + `VAULT_TOKEN`. Same model as KMS. ✅ Acceptable.

3. **Cloud-provider secret manager** (GCP Secret Manager, Azure Key Vault,
   1Password Connect) — wire via the `HSM_CREDENTIAL_MASTER_KEY_*` env that
   matches the provider. Same posture as KMS. ✅ Acceptable.

### Acceptable sources (non-production)

4. **Direct env var** — `HSM_CREDENTIAL_MASTER_KEY=<base64-32-bytes>`. Only
   for local development and CI. ⚠️ Never use in production: a process listing
   or `/proc/<pid>/environ` exposes the master key to any process running as
   the same user.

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
2. Deploy hsm_console with **both** the old and new key IDs set:
   `HSM_CREDENTIAL_MASTER_KEY_KMS_KEY_ID_NEW=arn:…` and the old one as the
   default — the application reads with old, writes with new
3. Run the re-encrypt batch: `cargo run --bin hsm_credentials_rekey` (this
   binary is pending — see follow-up below)
4. Remove the old key ID from env; deploy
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

1. **`hsm_credentials_rekey` binary doesn't exist yet.** Rotation of the master
   key requires either downtime or a manual SQL re-encrypt. File a task.

2. **No per-tenant data keys.** The same master key encrypts every workspace's
   secrets. Compromise of the master key compromises all tenants. HKDF-derived
   per-tenant keys with the master as input is a one-week task and is the
   right enterprise posture.

3. **Daemon-to-console auth is open.** Any process that can reach
   `/api/company/companies/:id/runtime/daemons/register` can claim to be a
   daemon. Token-gate the runtime registry endpoints with the same shape as
   the OpenAI v1 passthrough.

4. **No envelope-encryption story for `recorded_fixtures`.** Eval-pack
   fixtures are stored unencrypted in `company_eval_packs.recorded_fixtures`.
   For most workloads that's fine (prompts and synthetic responses), but a
   fixture set that exercised real customer prompts would leak. Document the
   "don't put real customer data in fixtures" rule explicitly in the pack
   creation flow.

5. **TLS-to-Postgres is not enforced.** `sslmode=disable` is accepted by the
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
- **GDPR / right-to-erasure** — full per-tenant data deletion is supported
  by `DELETE FROM companies WHERE id = $1 CASCADE` once RLS is enforced; the
  cascade definitions in the schema already drop all per-tenant rows.

The runbook itself is a SOC 2 artifact. Update it whenever any of the above
changes.
