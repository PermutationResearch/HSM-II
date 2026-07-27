use uuid::Uuid;

pub(super) async fn insert_claim_operation(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    status: &str,
    classification: Option<&str>,
    external_status: Option<&str>,
    event_kind: Option<&str>,
) -> Uuid {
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
    .unwrap();
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by
           ) VALUES(
               $1,$2,$3,'claim',$4,'test-request-hash','prepared',$5,'test'
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(format!("test-claim-{}", Uuid::new_v4()))
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .unwrap();
    if status != "prepared" {
        let attempt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_attempts(
                   operation_id,attempt_number,execution_key,executor_identity,
                   executor_version,expected_before,expected_after
               ) VALUES($1,1,$2,'test','test','open','in_progress')
               RETURNING id"#,
        )
        .bind(operation_id)
        .bind(format!("test-execution-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
            .bind(operation_id)
            .execute(pool)
            .await
            .unwrap();
        if status != "executing" {
            let classification = classification.expect("settled fixture classification");
            sqlx::query(
                r#"INSERT INTO company_bead_outbox_attempt_results(
                       attempt_id,resolution_hash,classification,external_status,detail
                   ) VALUES(
                       $1,repeat('0',64),$2,$3,
                       jsonb_build_object(
                           'schema','company_os.bead_outbox_observation.v1',
                           'classification',$2::text,
                           'external_status',$3::text
                       )
                   )"#,
            )
            .bind(attempt_id)
            .bind(classification)
            .bind(external_status)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"UPDATE company_bead_outbox_operations
                   SET status=$2,
                       external_observation=jsonb_build_object(
                           'schema','company_os.bead_outbox_observation.v1',
                           'classification',$3::text,
                           'external_status',$4::text
                       ),
                       resolution_hash=repeat('0',64)
                   WHERE id=$1"#,
            )
            .bind(operation_id)
            .bind(status)
            .bind(classification)
            .bind(external_status)
            .execute(pool)
            .await
            .unwrap();
        }
    }
    if let Some(event_kind) = event_kind {
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,$2)",
        )
        .bind(operation_id)
        .bind(event_kind)
        .execute(pool)
        .await
        .unwrap();
    }
    operation_id
}
