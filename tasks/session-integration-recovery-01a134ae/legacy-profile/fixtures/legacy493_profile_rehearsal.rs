//! Real generated-database rehearsal. This executable requires the named owned
//! fixture runner and all five role-separated URLs; it never chooses defaults.
//! Identity/device bootstrap is synthetic. Delegations/tokens are issued only
//! by the same protected database issuers used by public signed exchanges.
use anyhow::{ensure, Context, Result};
use company_os_core::migration_history::MigrationIntent;
use company_os_core::migration_profile::{MigrationProfile, ResolvedMigrationProfile};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::{borrow::Cow, collections::BTreeSet};
use uuid::Uuid;

const LANES: [(&str, &str, &str); 5] = [
    ("HSM_COMPANY_OS_DATABASE_URL", "hsm_company_runtime", "company_runtime_login"),
    ("HSM_COMPANY_OS_MIGRATION_DATABASE_URL", "hsm_company_migration_owner", "company_migration_login"),
    ("HSM_COMPANY_OS_EXECUTOR_DATABASE_URL", "hsm_company_executor", "company_executor_login"),
    ("HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL", "hsm_company_reconciler", "company_reconciler_login"),
    ("HSM_COMPANY_OS_READ_ONLY_DATABASE_URL", "hsm_company_readonly", "company_readonly_login"),
];

#[tokio::test]
async fn generated_five_role_legacy_profile_rehearsal() -> Result<()> {
    ensure!(std::env::var("HSM_LEGACY_REHEARSAL_OWNED").as_deref() == Ok("generated_cluster"),
            "use the owned named legacy-profile fixture runner");
    let mut pools = Vec::new();
    for (key, role, login) in LANES {
        let url = std::env::var(key).with_context(|| format!("missing fixture lane {key}"))?;
        let pool = PgPoolOptions::new().max_connections(3).after_connect(move |connection, _| {
            Box::pin(async move {
                sqlx::query(&format!("SET ROLE {role}")).execute(connection).await?;
                Ok(())
            })
        }).connect(&url).await?;
        let row = sqlx::query("SELECT session_user::text AS login, current_user::text AS capability, rolsuper, rolbypassrls FROM pg_roles WHERE rolname=current_user")
            .fetch_one(&pool).await?;
        ensure!(row.get::<String,_>("login") == login && row.get::<String,_>("capability") == role,
                "unexpected identity in fixture lane {key}");
        ensure!(!row.get::<bool,_>("rolsuper") && !row.get::<bool,_>("rolbypassrls"),
                "fixture capability must be neither superuser nor BYPASSRLS");
        pools.push(pool);
    }
    let result = rehearse(&pools[0], &pools[1], &pools[4]).await;
    for pool in pools { pool.close().await; }
    result
}

async fn rehearse(runtime: &PgPool, migration: &PgPool, readonly: &PgPool) -> Result<()> {
    let mode = std::env::var("HSM_LEGACY_REHEARSAL_MODE")?;
    let profile = MigrationProfile::Legacy493.resolve()?;
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    if mode == "missing_lane" {
        let before = fingerprint(migration).await?;
        // This executable has exactly one test. Remove only its own configured
        // migration lane after opening the fixture observer; no other task/env changes.
        std::env::remove_var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL");
        let error = match company_os_core::database::connect_optional_with_migrations(false).await {
            Err(error) => error,
            Ok(_) => anyhow::bail!("missing migration lane must refuse before connecting runtime"),
        };
        ensure!(error.to_string().contains("exact history preflight requires"), "{error:#}");
        ensure!(fingerprint(migration).await? == before, "missing-lane refusal changed database");
        println!("legacy_profile: missing migration lane refused; no database change");
        return Ok(());
    }
    ensure!(mode == "fresh" || mode == "upgrade", "unknown owned fixture mode");
    let ledger_before = ledger(migration).await?;
    if mode == "upgrade" {
        ensure!(ledger_before.len() == 493, "upgrade requires exact fixture493");
        profile.preflight_database(migration, MigrationIntent::Upgrade).await?;
        let before = fingerprint(migration).await?;
        let error = MigrationProfile::Canonical.resolve()?.verify_or_apply(migration, MigrationIntent::Upgrade)
            .await.expect_err("canonical must refuse real493 before backfills");
        ensure!(error.to_string().contains("20261013010000"), "{error:#}");
        ensure!(fingerprint(migration).await? == before, "canonical refusal committed DDL or ledger change");
    } else {
        profile.verify_or_apply(migration, MigrationIntent::Serve).await?;
    }
    let fixture = seed(migration, "owner").await?;
    let desktop = issue(runtime, &fixture, false).await?;
    scope(runtime, fixture.company, &desktop.principal, "company_os:tasks", true).await?;
    scope(runtime, fixture.company, &desktop.principal, "company_os:assignments", true).await?;
    let authority_before = authority_snapshot(migration, &fixture).await?;
    if mode == "upgrade" {
        // Original71500 must fail on a real, public-issuer-created Assignment root.
        let original = include_str!("../../../migrations/20261007150000__agent_app_sessions.sql");
        let mut tx = migration.begin().await?;
        let error = sqlx::raw_sql(original).execute(&mut *tx).await
            .expect_err("original71500 must reject baseline desktop Assignments");
        ensure!(error.as_database_error().and_then(|e| e.code()).as_deref() == Some("23514"), "unexpected original71500 failure: {error}");
        tx.rollback().await?;
        ensure!(authority_snapshot(migration, &fixture).await? == authority_before,
                "original71500 red rehearsal changed authority");
        for version in [20261007150000, 20261008030000, 20261012010000, 20261013020100, 20261013020200] {
            apply_prefix(&profile, migration, &baseline, version).await?;
            profile.preflight_database(migration, MigrationIntent::Upgrade).await?;
            ensure!(profile.preflight_database(migration, MigrationIntent::Serve).await.is_err(),
                    "incomplete prefix must refuse serving");
            scope(runtime, fixture.company, &desktop.principal, "company_os:tasks", true).await?;
            scope(runtime, fixture.company, &desktop.principal, "company_os:assignments", true).await?;
            ensure!(authority_snapshot(migration, &fixture).await? == authority_before,
                    "prefix {version} changed retained desktop authority IDs/shape");
            if version == 20261008030000 {
                // Isolate original80300's liveness regression after compatible CHECK.
                let source = include_str!("../../../migrations/20261008030000__human_crm_capture_agent_exchange.sql");
                let start = source.find("CREATE OR REPLACE FUNCTION public.company_human_desktop_delegation_root_is_live(").context("original root")?;
                let end = start + source[start..].find("$$;").context("root terminator")? + 3;
                let mut tx = migration.begin().await?;
                sqlx::raw_sql(&source[start..end]).execute(&mut *tx).await?;
                let live: bool = sqlx::query_scalar("SELECT public.company_human_desktop_delegation_root_is_live($1,$2)")
                    .bind(fixture.company).bind(desktop.assignment_delegation).fetch_one(&mut *tx).await?;
                ensure!(!live, "original80300 must reject existing Assignment root");
                tx.rollback().await?;
                scope(runtime, fixture.company, &desktop.principal, "company_os:assignments", true).await?;
            }
            println!("legacy_profile: real committed prefix {version} retained desktop Tasks/Assignments");
        }
        profile.verify_or_apply(migration, MigrationIntent::Upgrade).await?;
        let upgraded = ledger(migration).await?;
        let retained: Vec<_> = upgraded.iter().filter(|(version,_)| baseline.contains(version)).cloned().collect();
        ensure!(retained == ledger_before, "upgrade changed a recorded493 ledger row");
    }
    profile.verify_or_apply(migration, MigrationIntent::Serve).await?;
    let before_repeat = fingerprint(migration).await?;
    profile.verify_or_apply(migration, MigrationIntent::Upgrade).await?;
    ensure!(fingerprint(migration).await? == before_repeat, "completed upgrade was not idempotent");
    ensure!(authority_snapshot(migration, &fixture).await? == authority_before,
            "full upgrade changed baseline desktop authority");
    let crm = issue(runtime, &fixture, true).await?;
    scope(runtime, fixture.company, &crm.principal, "company_os:tasks", true).await?;
    scope(runtime, fixture.company, &crm.principal, "company_os:assignments", false).await?;
    ensure!(crm.worker != desktop.worker, "CRM and desktop must stay distinct");
    let before_poison = ledger(migration).await?;
    let pin = before_poison.iter().find(|(v,_)| *v == 20261013010000).context("collision row")?.1.clone();
    sqlx::query("UPDATE public._sqlx_migrations SET checksum=decode(repeat('00',48),'hex') WHERE version=20261013010000").execute(migration).await?;
    let poisoned = fingerprint(migration).await?;
    let refusal = profile.verify_or_apply(migration, MigrationIntent::Upgrade).await;
    ensure!(refusal.is_err() && fingerprint(migration).await? == poisoned, "poisoned-ledger refusal changed fixture");
    sqlx::query("UPDATE public._sqlx_migrations SET checksum=$1 WHERE version=20261013010000").bind(pin).execute(migration).await?;
    profile.verify_or_apply(migration, MigrationIntent::Serve).await?;
    let unauthorized = seed(migration, "member").await?;
    issue_refused(runtime, &unauthorized).await?;
    let revoked = seed(migration, "owner").await?;
    let prior = issue(runtime, &revoked, false).await?;
    let mut tx = migration.begin().await?; tenant(&mut tx, revoked.company).await?;
    sqlx::query("UPDATE public.company_device_authorizations SET status='revoked',revoked_at=clock_timestamp(),revocation_reason='owned fixture' WHERE id=$1")
        .bind(revoked.authorization).execute(&mut *tx).await?; tx.commit().await?;
    issue_refused(runtime, &revoked).await?;
    scope(runtime, revoked.company, &prior.principal, "company_os:tasks", false).await?;
    scope(runtime, revoked.company, &prior.principal, "company_os:assignments", false).await?;
    let expired = seed(migration, "owner").await?;
    let expiring = issue(runtime, &expired, false).await?;
    let mut tx = migration.begin().await?; tenant(&mut tx, expired.company).await?;
    sqlx::query("UPDATE public.company_delegations SET expires_at=clock_timestamp()-interval '1 second' WHERE grantee_id=$1")
        .bind(expiring.worker).execute(&mut *tx).await?; tx.commit().await?;
    scope(runtime, expired.company, &expiring.principal, "company_os:tasks", false).await?;
    scope(runtime, expired.company, &expiring.principal, "company_os:assignments", false).await?;
    let denied = sqlx::query("INSERT INTO public.companies(slug,display_name) VALUES('readonly-refusal','refusal')").execute(readonly).await.unwrap_err();
    ensure!(denied.as_database_error().and_then(|e| e.code()).as_deref() == Some("42501"), "readonly write must refuse");
    let pools = company_os_core::database::connect_optional_pools().await?.context("full startup")?;
    pools.runtime.close().await; pools.executor.close().await;
    pools.reconciliation.close().await; pools.read_only.close().await;
    println!("legacy_profile: {mode}543 complete;493 history/desktop IDs preserved; CRM Tasks-only; member/revoked/expired/read-only refusals verified");
    Ok(())
}

async fn apply_prefix(profile: &ResolvedMigrationProfile, pool: &PgPool, baseline: &BTreeSet<i64>, through: i64) -> Result<()> {
    // Fixture-only setup: actual SQLx migrations create each ledger row. No
    // manufactured successful migration rows or checksum replacement is used.
    let migrator = sqlx::migrate::Migrator {
        migrations: Cow::Owned(profile.migrations().filter(|m| baseline.contains(&m.version) || m.version <= through).cloned().collect()),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    migrator.run(pool).await?;
    Ok(())
}

struct Fixture { company: Uuid, authorization: Uuid }
struct Issued { principal: String, worker: Uuid, assignment_delegation: Uuid }
async fn tenant(tx: &mut sqlx::Transaction<'_,sqlx::Postgres>, company: Uuid) -> Result<()> {
    sqlx::query("SELECT public.company_set_tenant_context($1)").bind(company).execute(&mut **tx).await?;
    Ok(())
}
async fn seed(pool: &PgPool, role: &str) -> Result<Fixture> {
    let mut tx = pool.begin().await?;
    let company: Uuid = sqlx::query_scalar("INSERT INTO public.companies(slug,display_name) VALUES($1,'Owned legacy fixture') RETURNING id")
        .bind(format!("legacy-{}",Uuid::new_v4())).fetch_one(&mut *tx).await?;
    tenant(&mut tx, company).await?;
    let identity: Uuid = sqlx::query_scalar("INSERT INTO public.human_identities(display_name) VALUES('Owned fixture identity') RETURNING id").fetch_one(&mut *tx).await?;
    let device: Uuid = sqlx::query_scalar("INSERT INTO public.human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,'Owned fixture device',$2,$3) RETURNING id")
        .bind(identity).bind("ERERERERERERERERERERERERERERERERERERERERERE=" )
        .bind(format!("{:x}",Sha256::digest(Uuid::new_v4().as_bytes()))).fetch_one(&mut *tx).await?;
    let member: Uuid = sqlx::query_scalar("INSERT INTO public.company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,$3,'company_agent',$4) RETURNING id")
        .bind(company).bind(identity).bind(role).bind(Uuid::new_v4()).fetch_one(&mut *tx).await?;
    let authorization: Uuid = sqlx::query_scalar("INSERT INTO public.company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id")
        .bind(company).bind(member).bind(device).bind(Uuid::new_v4()).fetch_one(&mut *tx).await?;
    tx.commit().await?; Ok(Fixture {company,authorization})
}
async fn issue(runtime: &PgPool, fixture: &Fixture, crm: bool) -> Result<Issued> {
    let mut tx = runtime.begin().await?; tenant(&mut tx, fixture.company).await?;
    let routine = if crm {"company_human_crm_capture_agent_token_issue"} else {"company_human_desktop_agent_token_issue"};
    let row = sqlx::query(&format!("SELECT * FROM public.{routine}($1,$2,$3,$4)"))
        .bind(fixture.company).bind(fixture.authorization)
        .bind(format!("{:x}",Sha256::digest(Uuid::new_v4().as_bytes()))).bind(60_i64).fetch_one(&mut *tx).await?;
    let worker: Uuid = row.get("agent_id"); let principal: String = row.get("principal");
    let assignment_delegation = if crm {Uuid::nil()} else {
        sqlx::query_scalar("SELECT id FROM public.company_delegations WHERE company_id=$1 AND grantee_id=$2 AND action_scope='company_os:assignments' AND status='active'")
            .bind(fixture.company).bind(worker).fetch_one(&mut *tx).await?
    };
    tx.commit().await?; Ok(Issued {principal,worker,assignment_delegation})
}
async fn issue_refused(runtime: &PgPool, fixture: &Fixture) -> Result<()> {
    let mut tx = runtime.begin().await?; tenant(&mut tx, fixture.company).await?;
    let error = sqlx::query("SELECT * FROM public.company_human_desktop_agent_token_issue($1,$2,$3,60::bigint)")
        .bind(fixture.company).bind(fixture.authorization).bind("1".repeat(64)).fetch_one(&mut *tx).await.unwrap_err();
    ensure!(error.as_database_error().and_then(|e| e.code()).as_deref() == Some("42501"), "{error}");
    tx.rollback().await?; Ok(())
}
async fn scope(pool: &PgPool, company: Uuid, principal: &str, wanted: &str, expected: bool) -> Result<()> {
    let mut tx = pool.begin().await?; tenant(&mut tx, company).await?;
    let found: Option<Uuid> = sqlx::query_scalar("SELECT id FROM public.company_active_delegation($1,$2,$3,false)")
        .bind(company).bind(principal).bind(wanted).fetch_optional(&mut *tx).await?;
    tx.rollback().await?;
    ensure!(found.is_some() == expected, "scope {wanted}: expected {expected}, observed {}",found.is_some()); Ok(())
}
async fn ledger(pool: &PgPool) -> Result<Vec<(i64,Vec<u8>)>> {
    Ok(sqlx::query_as("SELECT version,checksum FROM public._sqlx_migrations WHERE success ORDER BY version").fetch_all(pool).await?)
}
async fn authority_snapshot(pool: &PgPool, fixture: &Fixture) -> Result<String> {
    let mut tx = pool.begin().await?; tenant(&mut tx,fixture.company).await?;
    let value: String = sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(row) ORDER BY row.id)::text,'[]') FROM (SELECT id,company_id,grantor,grantee,action_scope,status,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id,parent_delegation_id,depth,redelegable FROM public.company_delegations WHERE company_id=$1) row")
        .bind(fixture.company).fetch_one(&mut *tx).await?;
    tx.rollback().await?; Ok(value)
}
async fn fingerprint(pool: &PgPool) -> Result<(String,String)> {
    let ledger: String = sqlx::query_scalar("SELECT coalesce(jsonb_agg(to_jsonb(row) ORDER BY row.version)::text,'[]') FROM (SELECT version,description,success,encode(checksum,'hex') AS checksum,installed_on,execution_time FROM public._sqlx_migrations) row").fetch_one(pool).await?;
    let schema: String = sqlx::query_scalar("SELECT jsonb_build_object('relations',(SELECT jsonb_agg(jsonb_build_array(c.oid,c.relname,c.relkind,c.relowner,c.relacl) ORDER BY c.oid) FROM pg_class c WHERE c.relnamespace='public'::regnamespace),'functions',(SELECT jsonb_agg(jsonb_build_array(p.oid,p.proname,p.proowner,p.proacl,p.prosrc) ORDER BY p.oid) FROM pg_proc p WHERE p.pronamespace='public'::regnamespace),'constraints',(SELECT jsonb_agg(jsonb_build_array(c.oid,pg_get_constraintdef(c.oid)) ORDER BY c.oid) FROM pg_constraint c WHERE c.connamespace='public'::regnamespace))::text").fetch_one(pool).await?;
    Ok((ledger,schema))
}
