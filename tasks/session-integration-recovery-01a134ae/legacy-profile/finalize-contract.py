from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout')
f=p/'crates/company-os-core/tests/legacy493_profile_rehearsal.rs';s=f.read_text()
s=s.replace('rehearse(&pools[0], &pools[1], &pools[4])','rehearse(&pools[0], &pools[1], &pools[2], &pools[3], &pools[4])')
s=s.replace('async fn rehearse(runtime: &PgPool, migration: &PgPool, readonly: &PgPool)', 'async fn rehearse(runtime: &PgPool, migration: &PgPool, executor: &PgPool, reconciler: &PgPool, readonly: &PgPool)')
s=s.replace('runtime_attestation_contract(runtime, migration, readonly)', 'runtime_attestation_contract(runtime, migration, executor, reconciler, readonly)')
s=s.replace('async fn runtime_attestation_contract(runtime: &PgPool, owner: &PgPool, readonly: &PgPool)', 'async fn runtime_attestation_contract(runtime: &PgPool, owner: &PgPool, executor: &PgPool, reconciler: &PgPool, readonly: &PgPool)')
s=s.replace('for pool in [runtime,readonly]', 'for pool in [runtime,executor,reconciler,readonly]')
s=s.replace('''    let denied=sqlx::query("SELECT * FROM public.company_migration_history_attestation()").fetch_all(readonly).await.expect_err("readonly function EXECUTE must refuse");
    ensure!(denied.as_database_error().and_then(|e|e.code()).as_deref()==Some("42501"), "readonly attestation permission: {denied}");''','''    for pool in [executor,reconciler,readonly] {
        let denied=sqlx::query("SELECT * FROM public.company_migration_history_attestation()").fetch_all(pool).await.expect_err("non-runtime function EXECUTE must refuse");
        ensure!(denied.as_database_error().and_then(|e|e.code()).as_deref()==Some("42501"), "non-runtime attestation permission: {denied}");
    }''')
s=s.replace('company_os_core::database::connect_optional_with_migrations(false).await?.context("four-lane startup")','company_os_core::database::connect_optional_pools().await?.context("four-lane startup")')
s=s.replace('''        for poison in ["checksum","dirty","unknown"] {''','''        let last_row: String=sqlx::query_scalar("SELECT to_jsonb(entry)::text FROM public._sqlx_migrations entry WHERE version=20261013120000").fetch_one(owner).await?;
        for poison in ["checksum","dirty","unknown","incomplete"] {''')
s=s.replace('''                _ => {sqlx::query("INSERT INTO public._sqlx_migrations''','''                "incomplete" => {sqlx::query("DELETE FROM public._sqlx_migrations WHERE version=20261013120000").execute(owner).await?;}
                _ => {sqlx::query("INSERT INTO public._sqlx_migrations''')
s=s.replace('''            ensure!(refused.is_err() && unchanged,"four-lane {poison}''','''            if poison == "incomplete" {
                sqlx::query("INSERT INTO public._sqlx_migrations SELECT (json_populate_record(NULL::public._sqlx_migrations,$1::json)).*").bind(&last_row).execute(owner).await?;
            }
            ensure!(refused.is_err() && unchanged,"four-lane {poison}''')
f.write_text(s)
f=p/'migrations/20261013120000__migration_history_attestation.sql';s=f.read_text().replace('''DO $$
BEGIN
''','''DO $$
DECLARE capability TEXT;
BEGIN
    FOREACH capability IN ARRAY ARRAY['hsm_company_executor','hsm_company_reconciler','hsm_company_readonly'] LOOP
        IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = capability) THEN
            EXECUTE format('REVOKE ALL ON FUNCTION public.company_migration_history_attestation() FROM %I', capability);
        END IF;
    END LOOP;
''');f.write_text(s)
(p/'docs/company-os/LEGACY493_PROFILE.md').write_text('''# Explicit legacy493 migration profile

This private candidate is uncompiled and unexecuted. It is unpublished and authorizes no operating rollout.

`HSM_COMPANY_OS_MIGRATION_PROFILE` defaults to `canonical`; the only alternate is `legacy493-v1`. The selected profile preserves all 493 recorded SQL checksums, including desktop assignments at 20261013010000. Canonical contains 544 entries; this profile contains 545. It accepts the exact approved 494 starting state only when the independently pinned UI forward 20261013110000 is already applied. The remaining ordered migrations number 52 from 493 and 51 from 494. Arbitrary gaps, dirty rows, unknown versions and checksum changes refuse before DDL.

Only this profile overrides four known-unapplied canonical versions: 20261005020000 and 20261011010000 use bounded catalog checks copied from the exact UI forward, preserving compatible existing UI tables, ACLs, policies, indexes and rows; 20261007150000 and 20261008030000 retain Desktop Tasks/Assignments while CRM stays Tasks-only. Canonical originals, profile copies and the registry are independently pinned and attested. Previously applied SQL bytes remain unchanged. Legacy erasure 20261013020200 remains a separate unapplied forward.

## Compatible caller contract

AUTO_MIGRATE=1 requires a distinct migration LOGIN and locked exact checksum/publication preflight before any ownership or migration DDL. Runtime credentials never authorize DDL. AUTO_MIGRATE=0 may retain the existing four distinct runtime, executor, reconciliation and read-only lanes, without migration credentials. A validated runtime connection takes the same SQLx advisory lock, calls the owner-installed SECURITY DEFINER STABLE attestation function, checks every version/checksum/success row plus profile completeness and publication, then releases and closes the detached connection. Cancellation closes the session and releases the lock.

The new 20261013120000 forward exposes only schema-history version/checksum/success. It grants EXECUTE to runtime and the owner only; direct ledger table SELECT stays denied to runtime, executor, reconciler and readonly. Older 493/494 databases without this owner-installed seam fail closed on four-lane startup until a reviewed owner upgrade installs it. An optional explicitly configured migration lane retains the owner verification path. No operating configuration or data was changed.

## Private verification

All existing proposal tests are preserved. The separate `legacy493_profile_rehearsal` executable requires the named generated cluster runner and five actual NOINHERIT logins. Synthetic identity/device/run/surface bootstrap is explicit; worker delegations and tokens come only from protected issuers used by signed public exchanges. Actual runtime writes populate retained UI input and refresh outcomes. These SQL tests do not prove HTTP signatures, native UI or the whole operator flow.

The runner owns fresh545, exact493+52 and approved494+51 fixtures. Tests cover original71500 CHECK and80300 liveness regressions, retained authority IDs and UI/refresh records through committed SQLx prefixes, idempotence, CRM scope limits, member/revoked/expired/read-only refusals, poisoned old-owner history before ownership DDL, all five role ACLs, actual four-lane startup and checksum/dirty/unknown/incomplete/missing-seam refusals, missing migration lane for AUTO_MIGRATE=1, and joined cancellation while holding the SQLx lock. Public app fixtures allow literal `upgrade_ui` only with the legacy generated-cluster marker and matching owned socket; canonical fixtures reject it.

Run only with an actual compiled receipt tied to the frozen source and selected-profile manifest. Cargo/PostgreSQL have not run for this candidate:

```sh
node scripts/company-os-legacy-profile-rehearsal.mjs --build-receipt /absolute/path/to/owned-build-receipt.json
```

Owned local Git publication fixtures verify exact ancestry/input bytes and are never evidence of real publication. Production Docker verifies published ancestry against the canonical repository. Operating promotion additionally requires a governed secure internal backup and restore check, exact-input clone rehearsal, full application gates, normal named profile publication, maintenance cutover and verified data/artifact rollback under concrete user approval.
''')
