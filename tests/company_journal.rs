//! The company journal (migration 20261001060000) must cover every append-only
//! company ledger, or a new ledger silently falls outside tamper evidence.
//!
//! A ledger is "append-only" here when it is a `*_events` table (or
//! `governance_events_stored`) with a `company_id`, guarded by a trigger that
//! fires BEFORE both UPDATE and DELETE. Each such table is either journaled
//! (`company_journal_tables`) or listed in [`NOT_JOURNALED`] with the reason.

use sqlx::PgPool;

/// Guarded ledgers deliberately outside the journal, with the reason. The
/// journal digests a row by `id`, so it needs a UUID `id` and a row that never
/// changes after insert.
const NOT_JOURNALED: &[(&str, &str)] = &[
    (
        "company_agent_substrate_operation_events",
        "no uuid id column",
    ),
    (
        "company_business_reconciliation_events",
        "no uuid id column",
    ),
    ("company_decision_episode_events", "no uuid id column"),
    ("company_extension_effect_events", "no uuid id column"),
    (
        "company_extension_effect_policy_events",
        "no uuid id column",
    ),
    (
        "company_extension_provider_authority_events",
        "no uuid id column",
    ),
    (
        "company_extension_provider_policy_events",
        "no uuid id column",
    ),
    (
        "company_extension_tenant_rollout_events",
        "no uuid id column",
    ),
    ("company_model_release_events", "no uuid id column"),
    ("company_os_agent_file_lease_events", "no uuid id column"),
    ("company_os_region_events", "no uuid id column"),
    ("company_surface_events", "no uuid id column"),
    ("company_vcs_broker_publication_events", "no uuid id column"),
    (
        "company_vcs_broker_workspace_clone_events",
        "no uuid id column",
    ),
    ("company_vcs_rewind_events", "no uuid id column"),
    ("company_vcs_workspace_intent_events", "no uuid id column"),
    (
        "company_worker_environment_lease_events",
        "no uuid id column",
    ),
    (
        "company_workflow_economics_run_events",
        "guard permits evidence updates, so rows change after insert",
    ),
    (
        "company_workflow_procurement_events",
        "commercial-evidence guard permits updates",
    ),
    (
        "company_workflow_value_events",
        "commercial-evidence guard permits updates",
    ),
    (
        "dead_star_royalty_events",
        "settlement status advances after insert",
    ),
];

#[sqlx::test(migrations = "./migrations")]
async fn every_append_only_company_ledger_is_journaled_or_excluded(pool: PgPool) {
    let guarded: Vec<String> = sqlx::query_scalar(
        r#"SELECT DISTINCT relation.relname::text
             FROM pg_trigger trigger_row
             JOIN pg_class relation ON relation.oid = trigger_row.tgrelid
             JOIN pg_namespace namespace ON namespace.oid = relation.relnamespace
            WHERE namespace.nspname = 'public'
              AND NOT trigger_row.tgisinternal
              AND (trigger_row.tgtype & 2) = 2
              AND (trigger_row.tgtype & 8) = 8
              AND (trigger_row.tgtype & 16) = 16
              AND (relation.relname LIKE '%\_events' OR relation.relname = 'governance_events_stored')
              AND EXISTS (
                  SELECT 1 FROM information_schema.columns column_row
                   WHERE column_row.table_schema = 'public'
                     AND column_row.table_name = relation.relname
                     AND column_row.column_name = 'company_id')
            ORDER BY 1"#,
    )
    .fetch_all(&pool)
    .await
    .expect("read guarded ledgers");
    let journaled: Vec<String> =
        sqlx::query_scalar("SELECT table_name FROM company_journal_tables ORDER BY 1")
            .fetch_all(&pool)
            .await
            .expect("read journaled ledgers");

    let uncovered: Vec<&String> = guarded
        .iter()
        .filter(|table| !journaled.contains(table))
        .filter(|table| !NOT_JOURNALED.iter().any(|(name, _)| name == table))
        .collect();
    assert!(
        uncovered.is_empty(),
        "append-only ledgers outside the company journal: {uncovered:?}. Journal them \
         (company_journal_tables + company_journal_enqueue trigger) or add them to \
         NOT_JOURNALED with the reason."
    );

    for (table, reason) in NOT_JOURNALED {
        assert!(
            !journaled.iter().any(|name| name == table),
            "{table} is both journaled and excluded ({reason})"
        );
    }

    // "no uuid id column" has to stay true, or the ledger could be journaled.
    for (table, _) in NOT_JOURNALED
        .iter()
        .filter(|(_, reason)| *reason == "no uuid id column")
    {
        let has_uuid_id: bool = sqlx::query_scalar(
            r#"SELECT EXISTS (
                   SELECT 1 FROM information_schema.columns
                    WHERE table_schema='public' AND table_name=$1
                      AND column_name='id' AND data_type='uuid')"#,
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .expect("read ledger id column");
        assert!(!has_uuid_id, "{table} has a uuid id, so journal it");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn every_journaled_ledger_has_the_enqueue_trigger(pool: PgPool) {
    // A ledger that was folded into another one is a view now. Its name stays
    // registered so that old entries can still be verified, and its rows are
    // journaled where they are stored: in every table the view reads.
    let missing: Vec<String> = sqlx::query_scalar(
        r#"WITH stored AS (
               SELECT journaled.table_name, usage.table_name AS source_table
                 FROM company_journal_tables journaled
                 LEFT JOIN information_schema.view_table_usage usage
                   ON usage.view_schema = 'public' AND usage.view_name = journaled.table_name)
           SELECT DISTINCT stored.table_name
             FROM stored
            WHERE NOT EXISTS (
                SELECT 1 FROM pg_trigger trigger_row
                 WHERE trigger_row.tgrelid =
                       to_regclass('public.' || COALESCE(stored.source_table, stored.table_name))
                   AND trigger_row.tgname = 'company_journal_enqueue'
                   AND trigger_row.tgenabled <> 'D')
            ORDER BY 1"#,
    )
    .fetch_all(&pool)
    .await
    .expect("read journal triggers");
    assert!(
        missing.is_empty(),
        "journaled ledgers missing the enqueue trigger: {missing:?}"
    );
}
