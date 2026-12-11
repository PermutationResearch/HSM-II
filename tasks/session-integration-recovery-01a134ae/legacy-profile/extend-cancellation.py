from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-legacy493-01a134ae/checkout/crates/company-os-core/tests/legacy493_profile_rehearsal.rs')
s=p.read_text().replace('cancellation_releases_held_migration_lock(migration).await?;','cancellation_releases_held_migration_lock(migration, None).await?;\n    cancellation_releases_held_migration_lock(migration, Some(runtime)).await?;')
s=s.replace('async fn cancellation_releases_held_migration_lock(pool: &PgPool)', 'async fn cancellation_releases_held_migration_lock(pool: &PgPool, runtime: Option<&PgPool>)')
s=s.replace('''    let waiting_pool = pool.clone();
    let task = tokio::spawn(async move {
        profile
            .verify_or_apply(&waiting_pool, MigrationIntent::Serve)
            .await
    });''','''    let attested = runtime.is_some();
    let waiting_pool = runtime.unwrap_or(pool).clone();
    let expected_login = if attested { "company_runtime_login" } else { "company_migration_login" };
    let task = tokio::spawn(async move {
        if attested { profile.verify_serving_runtime(&waiting_pool).await }
        else { profile.verify_or_apply(&waiting_pool, MigrationIntent::Serve).await }
    });''')
s=s.replace('activity.usename=session_user AND EXISTS','activity.usename=$1 AND EXISTS').replace(').fetch_optional(pool).await?;',').bind(expected_login).fetch_optional(pool).await?;')
p.write_text(s)
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/legacy-profile/core-compile-driver.py')
s=p.read_text().replace("'migration_history::tests::selected_profile_cannot_relabel_the_other_history']","'migration_history::tests::selected_profile_cannot_relabel_the_other_history','migration_history::tests::legacy_approved_494_accepts_only_pinned_ui_and_ordered_remaining_prefix']").replace('core_builds_and_three_pure_tests_passed','core_builds_and_four_pure_tests_passed')
p.write_text(s)
