//! Completion-receipt reconciliation for filesystem-backed dialogue turns.
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
const INGEST_ACTION: &str = "authored_dialogue_ingest";

/// Call after the store verifies a complete turn, including on a no-op retry.
/// The caller supplies scrubbed payload with its verified governance envelope.
pub async fn reconcile_ingest(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    session_id: &str,
    turn_id: &str,
    mut payload: Value,
) -> Result<Uuid, sqlx::Error> {
    payload
        .as_object_mut()
        .ok_or_else(|| sqlx::Error::Protocol("dialogue receipt payload must be an object".into()))?
        .insert("turn_id".into(), json!(turn_id));
    let mut tx = crate::database::begin_tenant_transaction(pool, company_id).await?;
    let key = json!([
        "dialogue_ingest_completion",
        company_id,
        session_id,
        turn_id
    ])
    .to_string();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    let existing: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM governance_events_stored
           WHERE company_id=$1 AND action=$2 AND subject_type='dialogue_session'
             AND subject_id=$3 AND payload->>'turn_id'=$4
           ORDER BY created_at, id LIMIT 1"#,
    )
    .bind(company_id)
    .bind(INGEST_ACTION)
    .bind(session_id)
    .bind(turn_id)
    .fetch_optional(&mut *tx)
    .await?;
    let id = if let Some(id) = existing {
        id
    } else {
        sqlx::query_scalar(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, $2, $3, 'dialogue_session', $4, $5, 'info') RETURNING id"#,
        ).bind(company_id).bind(actor).bind(INGEST_ACTION).bind(session_id)
            .bind(sqlx::types::Json(payload)).fetch_one(&mut *tx).await?
    };
    tx.commit().await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The isolated runner installs the complete real migration chain and
    // production roles. No shared DATABASE_URL is consumed by these probes.
    #[tokio::test]
    #[ignore = "run scripts/test-dialogue-receipts-postgres.sh"]
    async fn retries_reconcile_after_failure_and_concurrent_writers_share_one_receipt() {
        let admin = PgPool::connect(
            &std::env::var("HSM_DIALOGUE_TEST_DATABASE_URL").expect("isolated database URL"),
        )
        .await
        .unwrap();
        let runtime = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(&std::env::var("HSM_DIALOGUE_TEST_RUNTIME_URL").expect("isolated runtime URL"))
            .await
            .unwrap();
        let runtime_role: String = sqlx::query_scalar("SELECT current_user")
            .fetch_one(&runtime)
            .await
            .unwrap();
        assert_eq!(
            runtime_role, "hsm_company_runtime",
            "receipt behavior must use the production runtime capability role"
        );
        let company: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name,metadata) VALUES($1,'Dialogue proof','{}') RETURNING id")
            .bind(format!("dialogue-proof-{}", Uuid::new_v4())).fetch_one(&admin).await.unwrap();
        sqlx::raw_sql(r#"CREATE FUNCTION dialogue_receipt_test_fail() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.action='authored_dialogue_ingest' THEN RAISE EXCEPTION 'injected receipt persistence failure'; END IF; RETURN NEW; END $$;
            CREATE TRIGGER dialogue_receipt_test_fail BEFORE INSERT ON governance_events_stored
            FOR EACH ROW EXECUTE FUNCTION dialogue_receipt_test_fail();"#).execute(&admin).await.unwrap();
        let first = reconcile_ingest(
            &runtime,
            company,
            "owner",
            "session",
            "turn",
            json!({"schema": "company_os.dialogue_ingest.v1"}),
        )
        .await;
        assert!(
            first.is_err(),
            "failed receipt insert must not report completion"
        );
        sqlx::raw_sql("DROP TRIGGER dialogue_receipt_test_fail ON governance_events_stored; DROP FUNCTION dialogue_receipt_test_fail();")
            .execute(&admin).await.unwrap();
        let id = reconcile_ingest(&runtime, company, "owner", "session", "turn", json!({}))
            .await
            .expect("repair missing completion receipt");
        let retry = reconcile_ingest(&runtime, company, "owner", "session", "turn", json!({}))
            .await
            .unwrap();
        assert_eq!(retry, id, "retry returns the original receipt");

        let mut workers = tokio::task::JoinSet::new();
        for _ in 0..4 {
            let pool = runtime.clone();
            workers.spawn(async move {
                reconcile_ingest(&pool, company, "owner", "session", "concurrent", json!({})).await
            });
        }
        let mut ids = Vec::new();
        while let Some(result) = workers.join_next().await {
            ids.push(result.unwrap().unwrap());
        }
        assert!(
            ids.iter().all(|id| *id == ids[0]),
            "concurrent writers share the original receipt"
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events_stored WHERE company_id=$1 AND action='authored_dialogue_ingest'")
            .bind(company).fetch_one(&admin).await.unwrap();
        assert_eq!(
            count, 2,
            "one repaired turn plus one concurrently reconciled turn"
        );
        runtime.close().await;
        admin.close().await;
    }
}
