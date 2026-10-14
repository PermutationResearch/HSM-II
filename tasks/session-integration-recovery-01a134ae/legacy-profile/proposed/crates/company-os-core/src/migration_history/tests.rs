use super::{LedgerMigration, MigrationIntent};
use crate::migration_profile::{MigrationProfile, ResolvedMigrationProfile};
use std::collections::BTreeSet;

fn full(profile: &ResolvedMigrationProfile) -> Vec<LedgerMigration> {
    profile
        .migrations()
        .map(|m| LedgerMigration {
            version: m.version,
            checksum: m.checksum.to_vec(),
            success: true,
        })
        .collect()
}

#[test]
fn legacy_upgrade_accepts_only_exact_baseline_and_ordered_execution_prefix() {
    let profile = MigrationProfile::Legacy493
        .resolve()
        .expect("resolve pinned profile");
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    let all = full(&profile);
    let initial: Vec<_> = all
        .iter()
        .filter(|r| baseline.contains(&r.version))
        .cloned()
        .collect();
    let pending: Vec<_> = all
        .iter()
        .filter(|r| !baseline.contains(&r.version))
        .cloned()
        .collect();
    let canonical_count = MigrationProfile::Canonical
        .resolve()
        .expect("canonical")
        .migrations()
        .count();
    assert_eq!(initial.len(), 493);
    assert_eq!(all.len(), canonical_count + 1);
    assert_eq!(pending.len(), all.len() - initial.len());
    for count in 0..=pending.len() {
        let rows: Vec<_> = initial
            .iter()
            .chain(pending[..count].iter())
            .cloned()
            .collect();
        assert!(
            profile
                .validate_ledger(&rows, MigrationIntent::Upgrade)
                .is_ok(),
            "valid resume prefix {count}"
        );
        assert_eq!(
            profile
                .validate_ledger(&rows, MigrationIntent::Serve)
                .is_ok(),
            count == pending.len(),
            "serve prefix {count}"
        );
    }
    let mut hole = initial.clone();
    hole.push(pending[1].clone());
    assert!(profile
        .validate_ledger(&hole, MigrationIntent::Upgrade)
        .is_err());
    assert!(
        profile
            .validate_ledger(&[], MigrationIntent::Upgrade)
            .is_err(),
        "legacy is not an empty-database bypass"
    );
}

#[test]
fn every_baseline_checksum_is_checked_and_dirty_unknown_duplicate_rows_refuse() {
    let profile = MigrationProfile::Legacy493
        .resolve()
        .expect("resolve pinned profile");
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    let rows: Vec<_> = full(&profile)
        .into_iter()
        .filter(|r| baseline.contains(&r.version))
        .collect();
    for index in 0..rows.len() {
        let mut changed = rows.clone();
        changed[index].checksum[0] ^= 1;
        assert!(
            profile
                .validate_ledger(&changed, MigrationIntent::Upgrade)
                .is_err(),
            "changed baseline version {}",
            rows[index].version
        );
    }
    let mut dirty = rows.clone();
    dirty[0].success = false;
    assert!(profile
        .validate_ledger(&dirty, MigrationIntent::Upgrade)
        .is_err());
    let mut duplicate = rows.clone();
    duplicate.push(rows[0].clone());
    assert!(profile
        .validate_ledger(&duplicate, MigrationIntent::Upgrade)
        .is_err());
    let mut unknown = rows;
    unknown.push(LedgerMigration {
        version: i64::MAX,
        checksum: vec![0; 48],
        success: true,
    });
    assert!(profile
        .validate_ledger(&unknown, MigrationIntent::Upgrade)
        .is_err());
}

#[test]
fn selected_profile_cannot_relabel_the_other_history() {
    let canonical = MigrationProfile::Canonical.resolve().expect("canonical");
    let legacy = MigrationProfile::Legacy493.resolve().expect("legacy");
    assert!(canonical
        .validate_ledger(&full(&canonical), MigrationIntent::Serve)
        .is_ok());
    assert!(legacy
        .validate_ledger(&full(&legacy), MigrationIntent::Serve)
        .is_ok());
    assert!(canonical
        .validate_ledger(&full(&legacy), MigrationIntent::Serve)
        .is_err());
    assert!(legacy
        .validate_ledger(&full(&canonical), MigrationIntent::Serve)
        .is_err());
    let mut incomplete = full(&canonical);
    incomplete.pop();
    assert!(
        canonical
            .validate_ledger(&incomplete, MigrationIntent::Serve)
            .is_err(),
        "AUTO_MIGRATE=0 cannot serve missing schema"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn public_apply_rejects_wrong_checksum_before_any_schema_or_ledger_change(
    pool: sqlx::PgPool,
) {
    sqlx::query("UPDATE public._sqlx_migrations SET checksum=decode(repeat('00',48),'hex') WHERE version=20261013010000")
        .execute(&pool).await.expect("poison exactly one fixture checksum");
    let before = fingerprint(&pool).await;
    let profile = MigrationProfile::Canonical.resolve().expect("canonical");
    let error = profile
        .verify_or_apply(&pool, MigrationIntent::Upgrade)
        .await
        .expect_err("mismatch must refuse");
    assert!(
        error
            .to_string()
            .contains("checksum mismatch at 20261013010000"),
        "{error:#}"
    );
    assert_eq!(
        fingerprint(&pool).await,
        before,
        "refused public apply changed database"
    );
}

#[sqlx::test(migrations = false)]
async fn public_canonical_apply_refuses_real_493_history_before_backfills(pool: sqlx::PgPool) {
    let legacy = MigrationProfile::Legacy493.resolve().expect("legacy");
    let baseline: BTreeSet<_> = legacy.baseline_versions().collect();
    let migrator = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            legacy
                .migrations()
                .filter(|m| baseline.contains(&m.version))
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    migrator
        .run(&pool)
        .await
        .expect("replay exact baseline fixture");
    let before = fingerprint(&pool).await;
    let canonical = MigrationProfile::Canonical.resolve().expect("canonical");
    let error = canonical
        .verify_or_apply(&pool, MigrationIntent::Upgrade)
        .await
        .expect_err("493 collision must refuse");
    assert!(
        error
            .to_string()
            .contains("checksum mismatch at 20261013010000"),
        "{error:#}"
    );
    assert_eq!(
        fingerprint(&pool).await,
        before,
        "backfills committed before collision preflight"
    );
}

#[sqlx::test(migrations = false)]
async fn public_legacy_apply_preserves_baseline_data_and_repeats_idempotently(pool: sqlx::PgPool) {
    let profile = MigrationProfile::Legacy493.resolve().expect("legacy");
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    let migrator = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            profile
                .migrations()
                .filter(|m| baseline.contains(&m.version))
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    migrator
        .run(&pool)
        .await
        .expect("replay exact baseline fixture");
    sqlx::query("CREATE TABLE public.legacy_profile_data_fixture(id bigint PRIMARY KEY,payload text NOT NULL)")
        .execute(&pool).await.expect("create independent preservation fixture");
    sqlx::query(
        "INSERT INTO public.legacy_profile_data_fixture VALUES(1,'preserved operating fixture')",
    )
    .execute(&pool)
    .await
    .expect("seed independent preservation fixture");
    let original: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT version,checksum,success FROM public._sqlx_migrations ORDER BY version",
    )
    .fetch_all(&pool)
    .await
    .expect("capture baseline ledger");
    // This test intentionally requires real publication in an owned source
    // fixture. It must fail until that fixture/attested release is prepared.
    profile
        .verify_or_apply(&pool, MigrationIntent::Upgrade)
        .await
        .expect("published legacy upgrade");
    profile
        .verify_or_apply(&pool, MigrationIntent::Serve)
        .await
        .expect("complete legacy serving state");
    let upgraded: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT version,checksum,success FROM public._sqlx_migrations ORDER BY version",
    )
    .fetch_all(&pool)
    .await
    .expect("capture upgraded ledger");
    assert_eq!(upgraded.len(), profile.migrations().count());
    assert_eq!(
        upgraded
            .iter()
            .filter(|row| baseline.contains(&row.0))
            .cloned()
            .collect::<Vec<_>>(),
        original
    );
    let payload: String =
        sqlx::query_scalar("SELECT payload FROM public.legacy_profile_data_fixture WHERE id=1")
            .fetch_one(&pool)
            .await
            .expect("read preserved data");
    assert_eq!(payload, "preserved operating fixture");
    let before_repeat = fingerprint(&pool).await;
    profile
        .verify_or_apply(&pool, MigrationIntent::Upgrade)
        .await
        .expect("idempotent replay");
    assert_eq!(fingerprint(&pool).await, before_repeat);
}

#[sqlx::test(migrations = false)]
async fn public_legacy_upgrade_resumes_a_real_committed_prefix(pool: sqlx::PgPool) {
    let profile = MigrationProfile::Legacy493.resolve().expect("legacy");
    let baseline: BTreeSet<_> = profile.baseline_versions().collect();
    let first_pending: BTreeSet<_> = profile
        .migrations()
        .filter(|m| !baseline.contains(&m.version))
        .take(3)
        .map(|m| m.version)
        .collect();
    let setup = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            profile
                .migrations()
                .filter(|m| baseline.contains(&m.version) || first_pending.contains(&m.version))
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    setup
        .run(&pool)
        .await
        .expect("execute baseline and three actual backfills");
    profile
        .preflight_database(&pool, MigrationIntent::Upgrade)
        .await
        .expect("approved prefix");
    assert!(
        profile
            .preflight_database(&pool, MigrationIntent::Serve)
            .await
            .is_err(),
        "partial prefix must not serve"
    );
    profile
        .verify_or_apply(&pool, MigrationIntent::Upgrade)
        .await
        .expect("published profile resumes remaining work");
    profile
        .preflight_database(&pool, MigrationIntent::Serve)
        .await
        .expect("complete selected profile now present");
}

async fn fingerprint(pool: &sqlx::PgPool) -> (String, i64) {
    let ledger: String = sqlx::query_scalar("SELECT md5(string_agg(version::text||':'||encode(checksum,'hex')||':'||success::text,',' ORDER BY version)) FROM public._sqlx_migrations")
        .fetch_one(pool).await.expect("ledger fingerprint");
    let relations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_class WHERE relnamespace='public'::regnamespace",
    )
    .fetch_one(pool)
    .await
    .expect("schema relation count");
    (ledger, relations)
}
