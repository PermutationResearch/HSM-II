//! Contract coverage for the immutable review-annotation lifecycle stream.
//!
//! An annotation remains inert evidence. Replay preserves its delivery and
//! lease bindings; it never grants approval or mutation authority.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("review-annotation-events-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn review_annotation_history_replays_repairs_exports_and_tombstones(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let annotation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_os_review_annotations(
               company_id, agent_id, workspace_generation, backend, vcs_commit_id,
               path, file_digest, start_line, start_anchor, end_line, end_anchor,
               body, idempotency_key, lifecycle_state, principal,
               file_lease_generation, file_lease_fence_digest
           ) VALUES($1,'agent-review',1,'git','commit-1','src/lib.rs','digest-1',
                    1,'start',1,'end','initial review','review-idem','draft',
                    'principal-review',1,'legacy-unbound')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("annotation baseline");

    sqlx::query("UPDATE company_os_review_annotations SET body='updated review' WHERE id=$1")
        .bind(annotation_id)
        .execute(&pool)
        .await
        .expect("annotation transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_review_annotation($1,$2)",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_one(&pool)
    .await
    .expect("annotation replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["body"], "updated review");
    assert_eq!(replay.0 .0["principal"], "principal-review");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_review_annotation_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_one(&pool)
    .await
    .expect("annotation drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'review_annotation',$2,$3)")
            .bind(company_id)
            .bind(annotation_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("annotation checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    sqlx::query("ALTER TABLE company_os_review_annotations DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable annotation triggers");
    sqlx::query("UPDATE company_os_review_annotations SET body='corrupt cache' WHERE id=$1")
        .bind(annotation_id)
        .execute(&pool)
        .await
        .expect("corrupt annotation cache");
    sqlx::query("ALTER TABLE company_os_review_annotations ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("enable annotation triggers");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'review_annotation',$2,$3)")
            .bind(company_id)
            .bind(annotation_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("annotation repair");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let body: String = sqlx::query_scalar(
        "SELECT body FROM company_os_review_annotations WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_one(&pool)
    .await
    .expect("repaired annotation");
    assert_eq!(body, "updated review");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'review_annotation',$2,$3)")
            .bind(company_id)
            .bind(annotation_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("idempotent annotation repair");
    assert_eq!(retry.0["idempotent"], true);

    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'review_annotation',$2)")
            .bind(company_id)
            .bind(annotation_id)
            .fetch_one(&pool)
            .await
            .expect("annotation event head");
    assert_eq!(exported.0["aggregate_version"], 2);
    assert_eq!(exported.0["event_count"], 2);

    let identity_mutation = sqlx::query(
        "UPDATE company_os_review_annotations SET idempotency_key='forged' WHERE id=$1",
    )
    .bind(annotation_id)
    .execute(&pool)
    .await
    .expect_err("annotation identity must be immutable");
    assert_eq!(database_code(&identity_mutation).as_deref(), Some("23514"));

    sqlx::query("DELETE FROM company_os_review_annotations WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(annotation_id)
        .execute(&pool)
        .await
        .expect("annotation tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_review_annotation($1,$2)",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted annotation");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}
