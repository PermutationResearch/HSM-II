use super::super::memory_communities::MemoryCommunity;
use super::*;

async fn company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn shared_memory(pool: &PgPool, company_id: Uuid, title: &str, body: &str) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries(company_id,scope,title,body)
           VALUES($1,'shared',$2,$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(title)
    .bind(body)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn expected_singleton(pool: &PgPool, company_id: Uuid, memory_id: Uuid) -> MemoryCommunity {
    let source_version: String = sqlx::query_scalar(
        r#"SELECT md5(id::text || '|' || updated_at::text || '|' || title || '|'
                          || COALESCE(summary_l1, '') || '|' || body)
           FROM company_memory_entries WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(pool)
    .await
    .unwrap();
    synthesize_memory_communities(
        company_id,
        &[CommunityNodeInput {
            company_id,
            memory_id,
            source_version,
            is_latest: true,
        }],
        &[],
        &CommunityBudgets::default(),
    )
    .unwrap()
    .communities
    .remove(0)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn lazy_community_summary_ignores_matching_foreign_tenant_artifact(pool: PgPool) {
    let target_company = company(&pool, "community-summary-target").await;
    let foreign_company = company(&pool, "community-summary-foreign").await;
    let target_memory = shared_memory(
        &pool,
        target_company,
        "Target renewal",
        "Target-only renewal evidence",
    )
    .await;
    let foreign_memory = shared_memory(
        &pool,
        foreign_company,
        "Foreign renewal",
        "Foreign tenant sentinel",
    )
    .await;
    let expected = expected_singleton(&pool, target_company, target_memory).await;

    // The runtime role writes under RLS scaffolding: without the tenant GUC
    // the company_isolation policy must refuse the row, and with it set the
    // write must succeed. This pins that the summaries table is actually in
    // the RLS coverage set, not just granted.
    let mut runtime_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    let insert_summary = r#"INSERT INTO memory_community_summaries(
               company_id,community_id,policy_version,graph_version,source_version,
               summary_text,member_ids,citations)
           VALUES($1,$2,$3,$4,$5,'FOREIGN TENANT SENTINEL',$6,$7)"#;
    let ungoverned = sqlx::query(insert_summary)
        .bind(foreign_company)
        .bind(&expected.community_id)
        .bind(COMMUNITY_POLICY_VERSION)
        .bind(&expected.graph_version)
        .bind(&expected.source_version)
        .bind(vec![foreign_memory])
        .bind(json!([{
            "memory_id": foreign_memory,
            "source_version": "foreign-revision"
        }]))
        .execute(&mut *runtime_tx)
        .await;
    assert!(
        ungoverned.is_err(),
        "a runtime-role write without the tenant GUC must be refused by RLS"
    );
    drop(runtime_tx);

    let mut runtime_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(foreign_company)
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    sqlx::query(insert_summary)
        .bind(foreign_company)
        .bind(&expected.community_id)
        .bind(COMMUNITY_POLICY_VERSION)
        .bind(&expected.graph_version)
        .bind(&expected.source_version)
        .bind(vec![foreign_memory])
        .bind(json!([{
            "memory_id": foreign_memory,
            "source_version": "foreign-revision"
        }]))
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    runtime_tx.commit().await.unwrap();

    let poisoning_attempt = sqlx::query(
        r#"INSERT INTO memory_community_summaries(
               company_id,community_id,policy_version,graph_version,source_version,
               summary_text,member_ids,citations)
           VALUES($1,$2,$3,$4,$5,'CROSS TENANT POISON',$6,$7)"#,
    )
    .bind(target_company)
    .bind(&expected.community_id)
    .bind(COMMUNITY_POLICY_VERSION)
    .bind(&expected.graph_version)
    .bind(&expected.source_version)
    .bind(vec![foreign_memory])
    .bind(json!([{
        "memory_id": foreign_memory,
        "source_version": "foreign-revision"
    }]))
    .execute(&pool)
    .await;
    assert!(
        poisoning_attempt.is_err(),
        "a summary must not claim another company's memory IDs"
    );

    let ranked = lazy_community_ranked_ids(
        &pool,
        target_company,
        "renewal",
        &HybridSearchOptions::for_scope("shared", Uuid::nil()),
        8,
        8,
    )
    .await
    .unwrap();
    assert_eq!(ranked, vec![target_memory]);

    let target_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM memory_community_summaries WHERE company_id=$1")
            .bind(target_company)
            .fetch_one(&pool)
            .await
            .unwrap();
    let foreign_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM memory_community_summaries WHERE company_id=$1")
            .bind(foreign_company)
            .fetch_one(&pool)
            .await
            .unwrap();
    let target_summary: String = sqlx::query_scalar(
        "SELECT summary_text FROM memory_community_summaries WHERE company_id=$1",
    )
    .bind(target_company)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(target_rows, 1);
    assert_eq!(foreign_rows, 1);
    assert!(!target_summary.contains("FOREIGN TENANT SENTINEL"));
    assert!(target_summary.contains(&target_memory.to_string()));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn lazy_community_summary_reuses_current_and_appends_on_source_change(pool: PgPool) {
    let company_id = company(&pool, "community-summary-refresh").await;
    let memory_id = shared_memory(
        &pool,
        company_id,
        "Renewal status",
        "The renewal is pending.",
    )
    .await;
    let options = HybridSearchOptions::for_scope("shared", Uuid::nil());

    for _ in 0..2 {
        let ranked = lazy_community_ranked_ids(&pool, company_id, "renewal", &options, 8, 8)
            .await
            .unwrap();
        assert_eq!(ranked, vec![memory_id]);
    }
    let before: Vec<(String, String, String)> = sqlx::query_as(
        r#"SELECT graph_version,source_version,summary_text
           FROM memory_community_summaries WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        before.len(),
        1,
        "an unchanged graph must reuse its artifact"
    );
    assert!(before[0].2.contains("pending"));

    sqlx::query(
        r#"UPDATE company_memory_entries
           SET body='The renewal is approved.', updated_at=updated_at + interval '1 second'
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .execute(&pool)
    .await
    .unwrap();
    let ranked = lazy_community_ranked_ids(&pool, company_id, "renewal", &options, 8, 8)
        .await
        .unwrap();
    assert_eq!(ranked, vec![memory_id]);

    let after: Vec<(String, String, String)> = sqlx::query_as(
        r#"SELECT graph_version,source_version,summary_text
           FROM memory_community_summaries WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        after.len(),
        2,
        "a changed source must append a new artifact"
    );
    assert!(
        after.iter().all(|row| row.0 == before[0].0),
        "topology did not change"
    );
    assert_ne!(after[0].1, after[1].1, "source version must invalidate");
    assert!(after.iter().any(|row| row.2.contains("pending")));
    assert!(after.iter().any(|row| row.2.contains("approved")));
}

/// Every member edit mints a new summary version; retention must prune
/// superseded versions past the newest four while the current one survives,
/// and the trigger must refuse deleting the current version directly.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn summary_retention_prunes_superseded_versions_only(pool: PgPool) {
    let company_id = company(&pool, "community-summary-retention").await;
    let memory_id = shared_memory(&pool, company_id, "Renewal status", "revision zero").await;
    let options = HybridSearchOptions::for_scope("shared", Uuid::nil());

    for revision in 1..=6 {
        sqlx::query(
            r#"UPDATE company_memory_entries
               SET body=$3, updated_at=updated_at + interval '1 second'
               WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(memory_id)
        .bind(format!("renewal revision {revision}"))
        .execute(&pool)
        .await
        .unwrap();
        let ranked = lazy_community_ranked_ids(&pool, company_id, "renewal", &options, 8, 8)
            .await
            .unwrap();
        assert_eq!(ranked, vec![memory_id]);
    }

    let versions: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, summary_text FROM memory_community_summaries
           WHERE company_id=$1 ORDER BY created_at DESC, id DESC"#,
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        versions.len(),
        4,
        "superseded versions past the newest four must be pruned"
    );
    assert!(
        versions[0].1.contains("revision 6"),
        "the current version must survive retention"
    );

    let current_delete =
        sqlx::query("DELETE FROM memory_community_summaries WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(versions[0].0)
            .execute(&pool)
            .await;
    assert!(
        current_delete.is_err(),
        "the newest version must not be deletable while the company exists"
    );
    let superseded_delete =
        sqlx::query("DELETE FROM memory_community_summaries WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(versions[3].0)
            .execute(&pool)
            .await
            .unwrap();
    assert_eq!(superseded_delete.rows_affected(), 1);
}

/// A cross-cutting theme lives in three connected memories, each carrying one
/// facet of the query vocabulary, plus an unconnected decoy that repeats a
/// single facet token. Local lexical top-k ranks per entry, so the decoy's
/// term frequency buys it a slot and part of the theme falls out. The global
/// route scores the aggregated community summary (all three facets), so the
/// theme community outranks the decoy singleton and its full membership fills
/// the same budget.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn global_query_fixture_beats_local_lexical_top_k(pool: PgPool) {
    let company_id = company(&pool, "community-global-vs-local-topk").await;

    let checkout = shared_memory(
        &pool,
        company_id,
        "Checkout latency incident",
        "Retry storms slowed the purchase funnel during the June deploy.",
    )
    .await;
    let refunds = shared_memory(
        &pool,
        company_id,
        "Refunds backlog review",
        "Manual queue clearing left customers waiting eleven days.",
    )
    .await;
    let pricing = shared_memory(
        &pool,
        company_id,
        "Pricing experiment rollout",
        "The tiered plan pilot shipped to a fifth of tenants.",
    )
    .await;
    let decoy = shared_memory(
        &pool,
        company_id,
        "Pricing pricing pricing pricing digest",
        "Pricing pricing pricing pricing pricing pricing pricing pricing.",
    )
    .await;

    for (from, to) in [(checkout, refunds), (refunds, pricing)] {
        sqlx::query(
            r#"INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,confidence)
               VALUES($1,$2,$3,'related',0.9)"#,
        )
        .bind(company_id)
        .bind(from)
        .bind(to)
        .execute(&pool)
        .await
        .unwrap();
    }

    let query = "pricing checkout refunds";
    let theme: std::collections::HashSet<Uuid> = [checkout, refunds, pricing].into_iter().collect();

    let global_top: Vec<Uuid> = lazy_community_ranked_ids(
        &pool,
        company_id,
        query,
        &HybridSearchOptions::for_scope("shared", Uuid::nil()),
        8,
        3,
    )
    .await
    .unwrap();
    assert_eq!(global_top.len(), 3);
    assert_eq!(
        global_top
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>(),
        theme,
        "the aggregated community summary must place the whole theme ahead of the decoy singleton"
    );

    let mut local_options = HybridSearchOptions::for_scope("shared", Uuid::nil());
    local_options.surface = RetrievalSurface::Full;
    let local_top: Vec<ScoredCandidate> = fts_scored_ids(
        &pool,
        company_id,
        query,
        &local_options,
        "%pricing checkout refunds%",
        3,
    )
    .await
    .unwrap();
    // Non-exact retrieval deliberately overfetches the lexical corpus for fusion.
    // Compare its ranked output budget, not the whole candidate pool, with the
    // three memories returned by the community route above.
    let local_ids: std::collections::HashSet<Uuid> = local_top
        .iter()
        .take(3)
        .map(|candidate| candidate.id)
        .collect();
    assert!(
        local_ids.contains(&decoy),
        "the term-frequency decoy must win a local slot for this fixture to mean anything; got {local_top:?}"
    );
    assert!(
        theme.intersection(&local_ids).count() < 3,
        "local lexical top-k must miss part of the theme the global route covers; got {local_top:?}"
    );
}
