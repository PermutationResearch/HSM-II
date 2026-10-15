//! Append-only triggers must not break tenant erasure.
//!
//! THE HAZARD. An append-only trigger that refuses every DELETE is correct right
//! up until a company is erased. Company deletion arrives as a FK cascade, the
//! trigger sees a DELETE, refuses it, and the erasure fails — so the guard that
//! protects the audit trail is also the thing that makes the tenant
//! undeletable. The fix in this codebase is `pg_trigger_depth() > 1`: a DELETE
//! arriving from a cascade runs at depth ≥ 2 and is allowed through, while a
//! direct DELETE at depth 1 is still refused.
//!
//! WHY A CATALOG-DRIVEN TEST. Three tables carry that trigger today and only one
//! had any coverage. Writing one test per table would leave the fourth table
//! uncovered the day someone adds it — and the failure mode is not a test
//! failure, it is a tenant that cannot be erased, discovered during a deletion
//! request. So the structural half below discovers the triggers from
//! `pg_catalog` and holds every one of them to the invariant, including tables
//! that do not exist yet.
//!
//! THE FORWARD GUARD. Migration 20261013010200 gave every raising BEFORE DELETE
//! guard on a cascaded table the shared `company_erasure_cascade_permits`
//! exception. The checks above start from functions that already mention the
//! exemption, so they cannot see a guard that lost it; the forward guard walks
//! every raising guard on a cascaded table instead, so a later
//! `CREATE OR REPLACE` that drops the exception fails here.
//!
//! Run: `DATABASE_URL=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os \
//!       cargo test --test company_os_append_only_erasure`

use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Every non-internal trigger whose function mentions `pg_trigger_depth`.
async fn depth_exempt_tables(pool: &PgPool) -> Vec<String> {
    sqlx::query(
        r#"SELECT DISTINCT c.relname::text AS table_name
             FROM pg_trigger t
             JOIN pg_class c ON c.oid = t.tgrelid
             JOIN pg_proc  p ON p.oid = t.tgfoid
            WHERE NOT t.tgisinternal
              AND p.prokind = 'f'
              AND p.prosrc LIKE '%pg_trigger_depth%'
            ORDER BY 1"#,
    )
    .fetch_all(pool)
    .await
    .expect("catalog query")
    .into_iter()
    .map(|row| row.get::<String, _>("table_name"))
    .collect()
}

/// Tables reachable from `companies` by a chain of `ON DELETE CASCADE` FKs.
///
/// Reachability has to be transitive: `company_os_region_events` does not
/// reference `companies` directly, it cascades through
/// `company_os_region_identity`. A test that only checked for a direct FK would
/// call that table unreachable and be wrong — which is also precisely why its
/// DELETE arrives at trigger depth 2 rather than 1.
async fn cascade_reachable_from_companies(pool: &PgPool) -> Vec<String> {
    sqlx::query(
        r#"WITH RECURSIVE cascade_edge AS (
               SELECT con.conrelid AS child, con.confrelid AS parent
                 FROM pg_constraint con
                WHERE con.contype = 'f' AND con.confdeltype = 'c'
           ),
           reachable(oid) AS (
               SELECT 'public.companies'::regclass::oid
               UNION
               SELECT e.child FROM cascade_edge e JOIN reachable r ON e.parent = r.oid
           )
           SELECT c.relname::text AS table_name
             FROM reachable r JOIN pg_class c ON c.oid = r.oid
            ORDER BY 1"#,
    )
    .fetch_all(pool)
    .await
    .expect("reachability query")
    .into_iter()
    .map(|row| row.get::<String, _>("table_name"))
    .collect()
}

/// Raising BEFORE DELETE row-trigger functions on tables the company cascade
/// reaches whose body carries neither `pg_trigger_depth() > 1` nor a call to
/// `company_erasure_cascade_permits`, as `(table, function)` pairs.
///
/// Unlike [`depth_exempt_tables`] this does not start from functions that
/// already mention the exemption, so a guard that never had one, or a later
/// `CREATE OR REPLACE` that dropped it, is found.
async fn unexempted_cascaded_delete_guards(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query(
        r#"WITH RECURSIVE cascade_edge AS (
               SELECT con.conrelid AS child, con.confrelid AS parent
                 FROM pg_constraint con
                WHERE con.contype = 'f' AND con.confdeltype = 'c'
           ),
           reachable(oid) AS (
               SELECT e.child FROM cascade_edge e
                WHERE e.parent = 'public.companies'::regclass
               UNION
               SELECT e.child FROM cascade_edge e JOIN reachable r ON e.parent = r.oid
           )
           SELECT DISTINCT c.relname::text AS table_name,
                  p.oid::regprocedure::text AS function_name,
                  p.prosrc
             FROM pg_trigger t
             JOIN reachable r ON r.oid = t.tgrelid
             JOIN pg_class c ON c.oid = t.tgrelid
             JOIN pg_proc p ON p.oid = t.tgfoid
             JOIN pg_language l ON l.oid = p.prolang AND l.lanname = 'plpgsql'
            WHERE NOT t.tgisinternal
              AND (t.tgtype & 1) = 1      -- FOR EACH ROW
              AND (t.tgtype & 2) = 2      -- BEFORE
              AND (t.tgtype & 8) = 8      -- DELETE
              AND p.prosrc ~* '\mraise\M'
            ORDER BY 1, 2"#,
    )
    .fetch_all(pool)
    .await
    .expect("cascaded delete guard query")
    .into_iter()
    .filter_map(|row| {
        let body: String = row.get("prosrc");
        let normalised = body.split_whitespace().collect::<Vec<_>>().join(" ");
        let exempt = normalised.contains("pg_trigger_depth() > 1")
            || normalised.contains("company_erasure_cascade_permits(");
        (!exempt).then(|| (row.get("table_name"), row.get("function_name")))
    })
    .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn every_raising_delete_guard_on_a_cascaded_table_admits_company_erasure(pool: PgPool) {
    // Known positive first: a guard written today the way most ledgers were
    // written before 20261013010200 must be reported, or an empty result
    // below proves nothing about the query.
    sqlx::raw_sql(
        r#"CREATE TABLE erasure_probe_unguarded (
               id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
               company_id uuid NOT NULL REFERENCES companies(id) ON DELETE CASCADE);
           CREATE FUNCTION erasure_probe_forbid_mutation() RETURNS trigger
           LANGUAGE plpgsql AS $$
           BEGIN
               RAISE EXCEPTION 'erasure_probe_unguarded is append-only';
           END $$;
           CREATE TRIGGER erasure_probe_append_only
               BEFORE UPDATE OR DELETE ON erasure_probe_unguarded
               FOR EACH ROW EXECUTE FUNCTION erasure_probe_forbid_mutation();"#,
    )
    .execute(&pool)
    .await
    .expect("seed an unguarded probe ledger");
    let with_probe = unexempted_cascaded_delete_guards(&pool).await;
    assert!(
        with_probe
            .iter()
            .any(|(table, _)| table == "erasure_probe_unguarded"),
        "the detector missed a raising guard with no erasure exception: {with_probe:?}"
    );
    sqlx::raw_sql(
        "DROP TABLE erasure_probe_unguarded; DROP FUNCTION erasure_probe_forbid_mutation();",
    )
    .execute(&pool)
    .await
    .expect("drop probe ledger");

    // Every real guard admits the company's own cascade. A migration that
    // re-creates one of them without `company_erasure_cascade_permits` (or a
    // trigger-depth check) makes companies that used it undeletable again.
    let unexempted = unexempted_cascaded_delete_guards(&pool).await;
    assert!(
        unexempted.is_empty(),
        "BEFORE DELETE guards on cascaded tables raise without a company erasure \
         exception; deleting a company with rows there fails. Prepend \
         `IF TG_OP = 'DELETE' THEN IF public.company_erasure_cascade_permits(OLD.company_id) \
         THEN RETURN OLD; END IF; END IF;` (or `pg_trigger_depth() > 1` for tables without \
         company_id): {unexempted:#?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn every_append_only_trigger_exempts_the_erasure_cascade(pool: PgPool) {
    let tables = depth_exempt_tables(&pool).await;
    assert!(
        !tables.is_empty(),
        "no depth-exempt triggers found — either the guard was removed or this \
         query no longer matches how it is written, and both are silent failures"
    );

    for table in &tables {
        // The exemption must be a depth check, not merely a mention of the
        // function. `pg_trigger_depth() = 0` or a logged-and-ignored call would
        // both match a looser grep while still refusing the cascade.
        let body: String = sqlx::query_scalar(
            r#"SELECT string_agg(p.prosrc, E'\n')
                 FROM pg_trigger t
                 JOIN pg_proc p ON p.oid = t.tgfoid
                WHERE NOT t.tgisinternal AND p.prokind = 'f' AND t.tgrelid = $1::regclass"#,
        )
        .bind(format!("public.{table}"))
        .fetch_one(&pool)
        .await
        .expect("function body");
        let normalised: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            normalised.contains("pg_trigger_depth() > 1"),
            "{table} has an append-only trigger without the `pg_trigger_depth() > 1` \
             cascade exemption; erasing a company that owns rows here will fail"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn every_append_only_table_is_actually_reachable_by_the_cascade(pool: PgPool) {
    // The exemption is only worth anything if the cascade reaches the table at
    // all. A depth-exempt trigger on a table with no CASCADE path from
    // `companies` means the rows simply survive erasure — the opposite failure,
    // and one the exemption itself cannot reveal.
    let tables = depth_exempt_tables(&pool).await;
    let reachable = cascade_reachable_from_companies(&pool).await;
    for table in &tables {
        assert!(
            reachable.contains(table),
            "{table} refuses direct DELETEs and is NOT reachable from companies by \
             an ON DELETE CASCADE chain, so its rows outlive tenant erasure"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_direct_delete_is_refused_but_company_erasure_succeeds(pool: PgPool) {
    // The behavioural half. The two structural tests above prove the shape;
    // this proves the shape actually behaves, end to end, on a real row.
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies (slug, display_name, issue_key_prefix)
         VALUES ('erasure-probe','Erasure Probe','ERA') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");

    // The row has to satisfy the ratchet's own guards, not just its columns:
    // `metric` is an enum-shaped CHECK, `dataset_content_hash` must be 64 hex
    // chars, and a first bound for a metric must be `establish` (a trigger, not
    // a constraint — `raise` is only legal once a bound already exists).
    sqlx::query(
        "INSERT INTO company_quality_ratchet
             (company_id, metric, higher_is_better, bound_value, direction,
              established_by, dataset_content_hash)
         VALUES ($1, 'mean_score', true, 1.0, 'establish', 'append-only-test',
                 'd0000000000000000000000000000000000000000000000000000000000000ff')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed ratchet row");

    // Depth 1: refused.
    let direct = sqlx::query("DELETE FROM company_quality_ratchet WHERE company_id = $1")
        .bind(company_id)
        .execute(&pool)
        .await;
    match direct {
        Err(_) => {}
        Ok(result) => {
            // A trigger that silently returns without deleting is also a pass
            // for "refused" — what must never happen is the row disappearing.
            assert_eq!(
                result.rows_affected(),
                0,
                "a direct DELETE removed an append-only row"
            );
        }
    }
    let survived: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_quality_ratchet WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count after direct delete");
    assert_eq!(survived, 1, "append-only row must survive a direct DELETE");

    // Depth 2: the erasure cascade must get through.
    sqlx::query("DELETE FROM companies WHERE id = $1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect(
            "erasing a company must cascade through the append-only trigger — \
             this failing is the tenant-undeletable bug the exemption exists to prevent",
        );

    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_quality_ratchet WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count after erasure");
    assert_eq!(remaining, 0, "erasure left append-only rows behind");
}
