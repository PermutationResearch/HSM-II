use super::{exploration, SELECTOR_VERSION};
use chrono::Utc;
use serde_json::json;
use sha2::Digest;
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use tokio::sync::oneshot;
use uuid::Uuid;

fn fixture_context_digest() -> String {
    "c".repeat(64)
}

async fn selection_fixture(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let selected_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Selected','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let other_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Other','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let author = super::tests::seed_selection_test_author(pool, company_id).await;
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'test','authored_flywheel_selection_recorded','task',$2,'{}','info','system') RETURNING id",
    )
    .bind(company_id)
    .bind(selected_task_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,
               author_principal_kind,author_principal_id,author_principal_token_id)
           VALUES($1,$2,$3,$4,1,'[]','[]','[]','not_required',$5,
                  'selection-test-author',$6,'company_agent',$7,$8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(selected_task_id)
    .bind(format!("{slug}-decision"))
    .bind(SELECTOR_VERSION)
    .bind(SqlxJson(json!({
        "advisory_context_digest": fixture_context_digest()
    })))
    .bind(receipt_id)
    .bind(author.principal_id)
    .bind(author.principal_token_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, selected_task_id, other_task_id, decision_id)
}

#[path = "slate_integrity_tests/exploration.rs"]
mod exploration_tests;
#[path = "slate_integrity_tests/sealing.rs"]
mod sealing_tests;
