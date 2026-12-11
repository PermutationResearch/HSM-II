from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout')
def edit(name,old,new):
 f=p/name;s=f.read_text();assert old in s,name;f.write_text(s.replace(old,new,1))
(p/'migrations/20261013120000__migration_history_attestation.sql').write_text('''-- Runtime-only checksum attestation; the SQLx ledger remains owner-private.
-- Startup acquires the same SQLx advisory lock before calling this read seam.
CREATE FUNCTION public.company_migration_history_attestation()
RETURNS TABLE(version BIGINT, checksum BYTEA, success BOOLEAN)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT ledger.version, ledger.checksum, ledger.success
    FROM public._sqlx_migrations AS ledger
    ORDER BY ledger.version
$$;
REVOKE ALL ON FUNCTION public.company_migration_history_attestation() FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_migration_history_attestation() TO hsm_company_runtime;
    END IF;
END $$;
COMMENT ON FUNCTION public.company_migration_history_attestation() IS
    'Read-only exact migration history for runtime startup; no ledger table grant or migration authority.';
''')
edit('crates/company-os-core/src/database.rs','''        migration_url.is_some(),
        "exact history preflight requires {MIGRATION_URL} even when auto-migration is disabled; runtime credentials are never a fallback"''','''        !run_migrations || migration_url.is_some(),
        "auto-migration requires {MIGRATION_URL}; runtime credentials are never a DDL fallback"''')
edit('crates/company-os-core/src/database.rs','''    let executor = connect_role_url(
''','''    if migration_url.is_none() {
        // A deployed AUTO_MIGRATE=0 caller needs no DDL credentials. Its validated
        // runtime role reads only the owner-published checksum attestation seam.
        let result = async {
            crate::migration_profile::MigrationProfile::from_environment()?
                .resolve()?
                .verify_serving_runtime(&runtime)
                .await
        }
        .await;
        if let Err(error) = result {
            runtime.close().await;
            return Err(error);
        }
    }
    let executor = connect_role_url(
''')
edit('crates/company-os-core/src/migration_history.rs','''    /// Preflight and SQLx execution share SQLx's own session advisory lock.
''','''    /// Serve using a validated runtime role without exposing owner credentials
    /// or direct ledger SELECT. This read-only seam never executes a migrator.
    /// Older databases without the owner-installed function fail closed.
    pub async fn verify_serving_runtime(&self, pool: &PgPool) -> Result<()> {
        let mut connection = pool.acquire().await?.detach();
        let result: Result<()> = async {
            connection.lock().await?;
            let rows: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
                "SELECT version, checksum, success FROM public.company_migration_history_attestation()",
            )
            .fetch_all(&mut connection)
            .await
            .context("owner-installed migration history attestation is required to serve without migration credentials")?;
            let ledger: Vec<_> = rows.into_iter().map(|(version, checksum, success)| LedgerMigration { version, checksum, success }).collect();
            self.validate_ledger(&ledger, MigrationIntent::Serve)?;
            crate::migration_provenance::verify_selected_profile(self)?;
            connection.unlock().await?;
            Ok(())
        }.await;
        let closed = connection.close().await;
        result?;
        closed?;
        Ok(())
    }

    /// Preflight and SQLx execution share SQLx's own session advisory lock.
''')
edit('scripts/company-os-integration-runtime.mjs',"assert(['fresh', 'upgrade'].includes(kind), 'private workflow database kind is required');","assert(['fresh', 'upgrade'].includes(kind) || (legacyFixture && kind === 'upgrade_ui'), 'private workflow database kind is required');")
f=p/'scripts/company-os-integration-runtime.test.mjs';f.write_text(f.read_text()+'''
test('canonical workflow refuses the legacy-only upgrade_ui kind', () => {
  const env = {...environment('integration_upgrade_ui'), HSM_INTEGRATION_DATABASE_KIND: 'upgrade_ui'};
  assert.match(invoke(env), /private workflow database kind is required/);
});
test('upgrade_ui refuses an absent generated legacy proof', () => {
  const env = {...environment('integration_upgrade_ui'), HSM_INTEGRATION_DATABASE_KIND: 'upgrade_ui', HSM_COMPANY_OS_MIGRATION_PROFILE: 'legacy493-v1'};
  assert.match(invoke(env), /legacy profile requires the owned generated fixture/);
});
test('owned legacy upgrade_ui still requires built app inputs', () => {
  const env = {...environment('integration_upgrade_ui'), HSM_INTEGRATION_DATABASE_KIND: 'upgrade_ui', HSM_COMPANY_OS_MIGRATION_PROFILE: 'legacy493-v1', HSM_LEGACY_REHEARSAL_OWNED: 'generated_cluster', HSM_INTEGRATION_FIXTURE_PG_SOCKET: '/private/tmp/cos-legacy493-pg-Abc123/socket'};
  assert.match(invoke(env), /built binary and production Console are required/);
});
''')
f=p/'crates/company-os-core/src/migration_history/tests.rs';s=f.read_text();s+='''
#[test]
fn legacy_approved_494_accepts_only_pinned_ui_and_ordered_remaining_prefix() {
    let profile = MigrationProfile::Legacy493.resolve().expect("legacy");
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    let all = full(&profile);
    let initial: Vec<_> = all.iter().filter(|r| baseline.contains(&r.version) || r.version == 20261013110000).cloned().collect();
    assert_eq!(initial.len(), 494);
    let pending: Vec<_> = all.iter().filter(|r| !baseline.contains(&r.version) && r.version != 20261013110000).cloned().collect();
    for count in 0..=pending.len() {
        let rows: Vec<_> = initial.iter().chain(pending[..count].iter()).cloned().collect();
        assert!(profile.validate_ledger(&rows, MigrationIntent::Upgrade).is_ok(), "approved494 prefix {count}");
        assert_eq!(profile.validate_ledger(&rows, MigrationIntent::Serve).is_ok(), count == pending.len());
    }
    let mut changed = initial.clone();
    changed.iter_mut().find(|r| r.version == 20261013110000).unwrap().checksum[0] ^= 1;
    assert!(profile.validate_ledger(&changed, MigrationIntent::Upgrade).is_err(), "UI checksum pin");
    let mut hole = initial;
    hole.push(pending[1].clone());
    assert!(profile.validate_ledger(&hole, MigrationIntent::Upgrade).is_err(), "494 is not permission for arbitrary holes");
}
''';f.write_text(s)
