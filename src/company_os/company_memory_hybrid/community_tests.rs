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

#[sqlx::test(migrations = "./migrations")]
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

    let mut runtime_tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO memory_community_summaries(
               company_id,community_id,policy_version,graph_version,source_version,
               summary_text,member_ids,citations)
           VALUES($1,$2,$3,$4,$5,'FOREIGN TENANT SENTINEL',$6,$7)"#,
    )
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

#[sqlx::test(migrations = "./migrations")]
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
