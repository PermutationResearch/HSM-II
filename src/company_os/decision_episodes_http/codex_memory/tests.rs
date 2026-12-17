use super::{append_evidence, canonical_input_digest, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn sends_only_current_shared_rule_for_this_task(pool: PgPool) {
    let mut tx = pool.begin().await.expect("start test transaction");
    let company_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let valid_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies (id, slug, display_name) VALUES ($1, $2, 'Evidence test')")
        .bind(company_id)
        .bind(format!("codex-memory-{company_id}"))
        .execute(&mut *tx)
        .await
        .expect("create evidence test tenant");
    sqlx::query(
        r#"INSERT INTO company_memory_entries
                  (company_id, id, scope, entity_type, entity_id, title, body, tags, version, valid_to)
           VALUES ($1, $2, 'shared', 'task', $3, 'Virelia route rule', 'Select blue.',
                   ARRAY['codex-share'], 7, NULL),
                  ($1, gen_random_uuid(), 'shared', 'task', $3, 'Virelia route rule', 'Expired decoy.',
                   ARRAY['codex-share'], 8, statement_timestamp() - interval '1 day'),
                  ($1, gen_random_uuid(), 'shared', 'task', $4, 'Virelia route rule', 'Other task decoy.',
                   ARRAY['codex-share'], 9, NULL),
                  ($1, gen_random_uuid(), 'shared', 'task', $3, 'Virelia route rule', 'Untagged decoy.',
                   ARRAY[]::text[], 10, NULL)"#,
    )
    .bind(company_id)
    .bind(valid_id)
    .bind(task_id.to_string())
    .bind(Uuid::new_v4().to_string())
    .execute(&mut *tx)
    .await
    .expect("seed current and ineligible rule versions");

    let mut input = json!({"decision":{"question":"Which Virelia route?"}});
    let references = append_evidence(&mut tx, company_id, task_id, "Virelia route", &mut input)
        .await
        .expect("retrieve task evidence");
    let expected = json!({
        "memory_id":valid_id, "version":7, "title":"Virelia route rule", "body":"Select blue."
    });
    assert_eq!(input["memory_evidence"], json!([expected]));
    assert_eq!(
        json!(references),
        json!([{
            "memory_id":valid_id, "version":7, "content_digest":canonical_input_digest(&expected)
        }])
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn verified_use_breaks_ties_only_for_the_same_excerpt(pool: PgPool) {
    let mut tx = pool.begin().await.expect("start test transaction");
    let company_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies (id, slug, display_name) VALUES ($1, $2, 'Evidence test')")
        .bind(company_id)
        .bind(format!("codex-calibration-{company_id}"))
        .execute(&mut *tx)
        .await
        .expect("create evidence test tenant");
    sqlx::query("INSERT INTO tasks (id, company_id, title, state, display_number) VALUES ($1, $2, 'Earlier task', 'open', 1)")
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("create earlier task");
    sqlx::query("UPDATE tasks SET state = 'done' WHERE company_id = $1 AND id = $2")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .expect("settle earlier task through its terminal-receipt trigger");

    let title = "Virelia \"route\" rule";
    let body = "Use the écluse.\nSelect blue.";
    let mut expected: Vec<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries (company_id, scope, title, body, tags, version)
           SELECT $1, 'shared', $2, $3, ARRAY['codex-share'], 7 FROM generate_series(1, 5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(title)
    .bind(body)
    .fetch_all(&mut *tx)
    .await
    .expect("seed five equally relevant and eligible rules");
    expected.sort_unstable();
    let credited_id = expected.pop().expect("fifth rule");
    let next_task = Uuid::new_v4();
    assert_eq!(ranked_rules(&mut tx, company_id, next_task).await, expected);

    let digest = canonical_input_digest(&json!({
        "memory_id":credited_id, "version":7, "title":title, "body":body
    }));
    let inserted = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, origin, payload)
           SELECT terminal.company_id, 'fixture', 'memory_retrieval_use_verified', 'decision_episode',
                  $3::uuid::text, 'system', jsonb_build_object(
                       'episode_id', $3::uuid, 'task_id', terminal.task_id, 'terminal_receipt_id', terminal.id,
                       'terminal_generation', terminal.terminal_generation, 'terminal_receipt_hash', terminal.receipt_hash,
                       'run_id', terminal.run_id, 'inference_receipt_id', gen_random_uuid(),
                       'observation_id', gen_random_uuid(), 'recommendation_sequence', 1,
                       'memory_id', $4::uuid, 'version', 7, 'content_digest', $5::text
                  )
             FROM company_terminal_receipts terminal
            WHERE company_id = $1 AND task_id = $2 AND receipt_kind = 'terminal_settled'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .bind(credited_id)
    .bind(digest)
    .execute(&mut *tx)
    .await
    .expect("record use of the exact excerpt against the canonical receipt");
    assert_eq!(inserted.rows_affected(), 1);
    let boosted: Vec<Uuid> = std::iter::once(credited_id)
        .chain(expected.iter().copied().take(3))
        .collect();
    assert_eq!(ranked_rules(&mut tx, company_id, next_task).await, boosted);

    sqlx::query("UPDATE company_memory_entries SET body = $3 WHERE company_id = $1 AND id = $2")
        .bind(company_id)
        .bind(credited_id)
        .bind("Use the écluse.\nSelect orange.")
        .execute(&mut *tx)
        .await
        .expect("edit the excerpt while keeping the same ID and version");
    assert_eq!(ranked_rules(&mut tx, company_id, next_task).await, expected);
}

async fn ranked_rules(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Vec<Uuid> {
    let mut input = json!({"decision":{"question":"Which Virelia route?"}});
    append_evidence(tx, company_id, task_id, "Virelia route", &mut input)
        .await
        .expect("retrieve ranked memory evidence")
        .into_iter()
        .map(|reference| reference.memory_id)
        .collect()
}
