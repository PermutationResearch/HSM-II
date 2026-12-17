from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout')
f=p/'crates/company-os-core/tests/legacy493_profile_rehearsal.rs';s=f.read_text()
a=s.index('    if mode == "missing_lane" {');b=s.index('    let ledger_before = ledger(migration).await?;',a)
s=s[:a]+'''    if mode == "missing_lane" || mode == "missing_seam" {
        let before = fingerprint(migration).await?;
        std::env::remove_var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL");
        let error = match company_os_core::database::connect_optional_with_migrations(mode == "missing_lane").await {
            Err(error) => error,
            Ok(_) => anyhow::bail!("missing owner lane or attestation must refuse"),
        };
        let message = if mode == "missing_lane" { "auto-migration requires" } else { "owner-installed migration history attestation is required" };
        ensure!(error.to_string().contains(message), "{error:#}");
        ensure!(fingerprint(migration).await? == before, "refusal changed database");
        println!("legacy_profile: {mode} refused; no database change");
        return Ok(());
    }
    ensure!(["fresh", "upgrade", "upgrade_ui"].contains(&mode.as_str()), "unknown owned fixture mode");
    let upgrading = mode != "fresh";
''' + s[b:]
s=s.replace('if mode == "upgrade" {','if upgrading {')
s=s.replace('ledger_before.len() == 493,','ledger_before.len() == if mode == "upgrade_ui" {494} else {493},')
s=s.replace('"upgrade requires exact fixture493"','"upgrade requires exact approved493/494 fixture"')
s=s.replace('let baseline: BTreeSet<_> = profile.baseline_versions().collect();','let mut baseline: BTreeSet<_> = profile.baseline_versions().collect();\n    if mode == "upgrade_ui" { baseline.insert(20261013110000); }',1)
s=s.replace('    if upgrading {\n        // Original71500','''    let mut ui_before = if mode == "upgrade_ui" { Some(seed_ui(runtime, migration, fixture.company).await?) } else { None };
    if upgrading {
        // Original71500''')
s=s.replace('''        for version in [
            20261007150000,''','''        for version in [
            20261005020000,
            20261007150000,''')
s=s.replace('''            20261008030000,
            20261012010000,''','''            20261008030000,
            20261011010000,
            20261012010000,''')
s=s.replace('''            if version == 20261008030000 {''','''            if let Some(before) = &ui_before {
                ensure!(ui_snapshot(migration, fixture.company).await? == *before, "prefix {version} changed UI input or refresh outcomes");
            } else if version == 20261011010000 {
                ui_before = Some(seed_ui(runtime, migration, fixture.company).await?);
            }
            if version == 20261008030000 {''')
s=s.replace('''    let before_repeat = fingerprint(migration).await?;''','''    if let Some(before) = &ui_before {
        ensure!(ui_snapshot(migration, fixture.company).await? == *before, "upgrade changed durable UI input or refresh outcome");
    } else {
        ui_before = Some(seed_ui(runtime, migration, fixture.company).await?);
    }
    runtime_attestation_contract(runtime, migration, readonly).await?;
    let before_repeat = fingerprint(migration).await?;''',1)
s=s.replace('''    ensure!(
        authority_snapshot(migration, &fixture).await? == authority_before,
        "full upgrade changed baseline desktop authority"
    );''','''    ensure!(
        authority_snapshot(migration, &fixture).await? == authority_before,
        "full upgrade changed baseline desktop authority"
    );
    ensure!(ui_snapshot(migration, fixture.company).await? == ui_before.context("UI fixture")?, "repeat changed durable UI data");''')
s=s.replace('{mode}543 complete;493 history','{mode}545 complete;493/494 history')
# Keep exact SQLx-applied approved494 row in the subset so SQLx itself sees it.
f.write_text(s)
f=p/'scripts/company-os-legacy-profile-rehearsal.mjs';s=f.read_text()
s=s.replace("      const result = { ...env, APP_ENV:","      const kinds = {integration_fresh:'fresh', integration_upgrade:'upgrade', integration_upgrade_ui:'upgrade_ui'};\n      if (!Object.hasOwn(kinds,database)) throw new Error('unknown owned fixture database');\n      const result = { ...env, APP_ENV:")
s=s.replace("database === 'integration_fresh' ? 'fresh' : 'upgrade'","kinds[database]")
s=s.replace('profile.migrations.length !== 543','profile.migrations.length !== 545').replace('size !== 543','size !== 545').replace('expected.size !== 542','expected.size !== 544')
s=s.replace("['20261013010000','20261007150000','20261008030000']","['20261013010000','20261005020000','20261007150000','20261008030000','20261011010000']")
s=s.replace('''    // The compiled public test performs actual selected-profile SQLx upgrade,''','''    check({...checks[0], name:'four-lane older history refuses missing attestation', env:{HSM_LEGACY_REHEARSAL_MODE:'missing_seam'}}, 'integration_upgrade');
    // The compiled public test performs actual selected-profile SQLx upgrade,''')
s=s.replace('''    for (const entry of checks.filter(row => row.kind === 'runtime' && (!row.database_kinds || row.database_kinds.includes('upgrade')))) check(entry, 'integration_upgrade');''','''    for (const entry of checks.filter(row => row.kind === 'runtime' && (!row.database_kinds || row.database_kinds.includes('upgrade')))) check(entry, 'integration_upgrade');
    createDatabase('integration_upgrade_ui');
    apply('approved494 baseline plus exact UI forward', 'integration_upgrade_ui', [...manifest.baseline, manifest.migrations.find(row=>row.version==='20261013110000')], true);
    check({...checks[0], name:'four-lane approved494 refuses missing attestation', env:{HSM_LEGACY_REHEARSAL_MODE:'missing_seam'}}, 'integration_upgrade_ui');
    for (const entry of checks.filter(row => row.kind === 'runtime' && (!row.database_kinds || row.database_kinds.includes('upgrade_ui')))) check(entry, 'integration_upgrade_ui');''')
s=s.replace('the50 pending','the52/51 pending').replace('runtimeLogs.length === 4','runtimeLogs.length === 7').replace('selected:543, pending:50','selected:545, pending:52, approved_ui_baseline:494, approved_ui_pending:51')
f.write_text(s)
f=p/'crates/company-os-core/tests/legacy493_profile_rehearsal.rs';f.write_text(f.read_text()+'''
// Synthetic projection bootstrap follows the production lifecycle trigger;
// UI inputs and refresh outcomes are then written as the real runtime role.
async fn seed_ui(runtime: &PgPool, owner: &PgPool, company: Uuid) -> Result<String> {
    let mut tx = owner.begin().await?;
    tenant(&mut tx, company).await?;
    let run: Uuid = sqlx::query_scalar("INSERT INTO public.agent_runs_stored(company_id,external_system) VALUES($1,'owned_legacy_rehearsal') RETURNING id").bind(company).fetch_one(&mut *tx).await?;
    let surface: Uuid = sqlx::query_scalar("INSERT INTO public.company_surface_documents(company_id,run_id,owner,provenance_kind,source_id,content,content_sha256) VALUES($1,$2,'owned fixture','runtime','owned-legacy-fixture','{\\"schema\\":\\"hsm.company_os.surface.v0\\"}'::jsonb,repeat('1',64)) RETURNING id").bind(company).bind(run).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let mut tx = runtime.begin().await?;
    tenant(&mut tx, company).await?;
    sqlx::query("INSERT INTO public.company_surface_input_state(company_id,surface_id,actor,node_key,input) VALUES($1,$2,'owned fixture','editor','retained input')").bind(company).bind(surface).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO public.company_operational_refresh_attempts(attempt_id,company_id,source,provider,outcome,duration_ms,started_at) VALUES($1,$2,'connector','owned_fixture','success',23,clock_timestamp())").bind(Uuid::new_v4()).bind(company).execute(&mut *tx).await?;
    tx.commit().await?;
    ui_snapshot(owner,company).await
}
async fn ui_snapshot(pool: &PgPool, company: Uuid) -> Result<String> {
    let mut tx = pool.begin().await?;
    tenant(&mut tx,company).await?;
    let snapshot: String = sqlx::query_scalar("SELECT jsonb_build_object('inputs',(SELECT jsonb_agg(to_jsonb(i) ORDER BY surface_id,actor,node_key) FROM public.company_surface_input_state i WHERE company_id=$1),'refresh',(SELECT jsonb_agg(to_jsonb(r) ORDER BY attempt_id) FROM public.company_operational_refresh_attempts r WHERE company_id=$1))::text").bind(company).fetch_one(&mut *tx).await?;
    tx.rollback().await?;
    Ok(snapshot)
}
async fn close_startup() -> Result<()> {
    let pools=company_os_core::database::connect_optional_with_migrations(false).await?.context("four-lane startup")?;
    pools.runtime.close().await;
    pools.executor.close().await;
    pools.reconciliation.close().await;
    pools.read_only.close().await;
    Ok(())
}
async fn runtime_attestation_contract(runtime: &PgPool, owner: &PgPool, readonly: &PgPool) -> Result<()> {
    for role in ["hsm_company_runtime","hsm_company_executor","hsm_company_reconciler","hsm_company_readonly","hsm_company_migration_owner"] {
        let allowed: bool = sqlx::query_scalar("SELECT has_function_privilege($1,'public.company_migration_history_attestation()','EXECUTE')").bind(role).fetch_one(owner).await?;
        ensure!(allowed == matches!(role,"hsm_company_runtime"|"hsm_company_migration_owner"), "attestation ACL widened to {role}");
    }
    for pool in [runtime,readonly] {
        let error=sqlx::query("SELECT version FROM public._sqlx_migrations").fetch_all(pool).await.expect_err("direct ledger SELECT must refuse");
        ensure!(error.as_database_error().and_then(|e|e.code()).as_deref()==Some("42501"), "direct ledger permission: {error}");
    }
    let denied=sqlx::query("SELECT * FROM public.company_migration_history_attestation()").fetch_all(readonly).await.expect_err("readonly function EXECUTE must refuse");
    ensure!(denied.as_database_error().and_then(|e|e.code()).as_deref()==Some("42501"), "readonly attestation permission: {denied}");
    let migration_url=std::env::var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL")?;
    std::env::remove_var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL");
    let result: Result<()> = async {
        close_startup().await?;
        let pin: Vec<u8>=sqlx::query_scalar("SELECT checksum FROM public._sqlx_migrations WHERE version=20261013010000").fetch_one(owner).await?;
        for poison in ["checksum","dirty","unknown"] {
            match poison {
                "checksum" => {sqlx::query("UPDATE public._sqlx_migrations SET checksum=decode(repeat('00',48),'hex') WHERE version=20261013010000").execute(owner).await?;}
                "dirty" => {sqlx::query("UPDATE public._sqlx_migrations SET success=false WHERE version=20261013010000").execute(owner).await?;}
                _ => {sqlx::query("INSERT INTO public._sqlx_migrations(version,description,success,checksum,execution_time) VALUES(9223372036854775807,'owned poison',true,decode(repeat('00',48),'hex'),0)").execute(owner).await?;}
            }
            let before=fingerprint(owner).await?;
            let refused=close_startup().await;
            let unchanged=fingerprint(owner).await?==before;
            // Restore only the owned synthetic poisoned row, even on assertion failure.
            sqlx::query("DELETE FROM public._sqlx_migrations WHERE version=9223372036854775807").execute(owner).await?;
            sqlx::query("UPDATE public._sqlx_migrations SET checksum=$1,success=true WHERE version=20261013010000").bind(&pin).execute(owner).await?;
            ensure!(refused.is_err() && unchanged,"four-lane {poison} history must refuse without mutation");
        }
        close_startup().await?;
        Ok(())
    }.await;
    std::env::set_var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL",migration_url);
    result?;
    println!("legacy_profile: runtime attestation ACL/direct SELECT denials; actual four-lane startup and checksum/dirty/unknown refusals verified");
    Ok(())
}
''')
