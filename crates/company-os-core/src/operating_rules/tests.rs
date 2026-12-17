use super::*;

async fn seed_task(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'leased','in_progress',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, task_id)
}

async fn pending(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, actor: &str) -> bool {
    let mut tx = pool.begin().await.unwrap();
    let pending = state_readback_pending_tx(&mut tx, company_id, task_id, actor)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    pending
}

async fn reset(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, actor: &str) {
    let mut tx = pool.begin().await.unwrap();
    record_context_reset_tx(&mut tx, company_id, task_id, actor, "compact")
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn readback(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, actor: &str) {
    let mut tx = pool.begin().await.unwrap();
    record_state_readback_tx(&mut tx, company_id, task_id, actor, &"a".repeat(64))
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wipe_is_pending_until_the_state_is_read_back(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed_task(&pool, "rule-memory-loss").await;
    assert!(
        !pending(&pool, company_id, task_id, "worker-a").await,
        "an agent that never lost context owes no readback"
    );

    reset(&pool, company_id, task_id, "worker-a").await;
    assert!(pending(&pool, company_id, task_id, "worker-a").await);
    assert!(
        pending(&pool, company_id, task_id, " WORKER-A").await,
        "the actor is matched trimmed and case-insensitively"
    );
    assert!(
        !pending(&pool, company_id, task_id, "worker-b").await,
        "one agent's wipe does not gate another"
    );

    readback(&pool, company_id, task_id, "worker-a").await;
    assert!(!pending(&pool, company_id, task_id, "worker-a").await);

    // Same transaction-second ordering: seq, not created_at, decides.
    reset(&pool, company_id, task_id, "worker-a").await;
    assert!(
        pending(&pool, company_id, task_id, "worker-a").await,
        "a second wipe needs a second readback"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_readback_must_carry_the_digest_of_the_state_it_delivered(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed_task(&pool, "rule-memory-digest").await;
    let mut tx = pool.begin().await.unwrap();
    let malformed =
        record_state_readback_tx(&mut tx, company_id, task_id, "worker-a", "not-a-digest").await;
    assert!(
        malformed.is_err(),
        "a readback without a state digest is not evidence"
    );
}
