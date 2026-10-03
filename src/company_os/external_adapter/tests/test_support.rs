use super::*;
use crate::company_os::bead_outbox::{ExecutionObservation, begin_execution, settle_execution};

pub(super) async fn reject_external_event(pool: &PgPool, event_type: &str) {
    assert!(
        event_type
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
        "test event type must be safe to embed in DDL"
    );
    sqlx::query(&format!(
        "ALTER TABLE run_execution_events ADD CONSTRAINT reject_selected_external_event CHECK (event_type <> '{event_type}')"
    ))
    .execute(pool)
    .await
    .expect("install receipt failure constraint");
}

pub(super) async fn reject_external_governance_action(pool: &PgPool, action: &str) {
    assert!(
        action
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
        "test governance action must be safe to embed in DDL"
    );
    sqlx::query(&format!(
        "ALTER TABLE governance_events_stored ADD CONSTRAINT reject_selected_external_governance CHECK (action <> '{action}')"
    ))
    .execute(pool)
    .await
    .expect("install governance receipt failure constraint");
}

pub(super) async fn settle_wake_claim(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
) {
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .fetch_one(pool)
    .await
    .expect("seed settled claim receipt");
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by
           ) VALUES($1,$2,$3,'claim',$4,'test-request-hash','prepared',$5,'test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(format!("test-external-claim-{}", Uuid::new_v4()))
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .expect("seed settled claim operation");
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'prepared')",
    )
    .bind(operation_id)
    .execute(pool)
    .await
    .expect("seed prepared claim event");
    begin_execution(pool, company_id, operation_id, "wake-claim", "test", "v1")
        .await
        .expect("begin settled claim operation");
    settle_execution(
        pool,
        company_id,
        operation_id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .expect("settle claim operation");
}
