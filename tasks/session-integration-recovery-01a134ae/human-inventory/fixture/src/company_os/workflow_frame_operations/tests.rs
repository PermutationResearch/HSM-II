use super::*;

fn source(kind: &str, status: &str) -> ReplayFrameSource {
    ReplayFrameSource {
        id: Uuid::new_v4(),
        node_id: "implement".into(),
        node_kind: kind.into(),
        status: status.into(),
        node_run_id: None,
        workflow_run_id: Uuid::new_v4(),
    }
}

#[test]
fn frame_diff_is_explicit_when_workspace_evidence_is_missing() {
    let left = json!({"id":Uuid::new_v4(),"status":"succeeded","output_digest":"sha256:a"});
    let right = json!({"id":Uuid::new_v4(),"status":"failed","output_digest":"sha256:b"});
    let diff = build_frame_diff(&left, &right);
    assert_eq!(diff["workspace"]["available"], false);
    assert_eq!(diff["history_mutated"], false);
    assert!(diff["changes"].as_array().unwrap().len() >= 2);
}

#[test]
fn replay_classifies_completed_destructive_effect_as_reusable() {
    let frame = source("task", "succeeded");
    let key = CycleKey {
        session_id: "session".into(),
        turn: 1,
    };
    let records = vec![
        CheckpointRecord::AssistantToolCall {
            key: key.clone(),
            call_id: "call-1".into(),
            tool_name: "deploy".into(),
            arguments: json!({}),
        },
        CheckpointRecord::ToolClaim {
            key: key.clone(),
            call_id: "call-1".into(),
            destructive: true,
        },
        CheckpointRecord::ToolResult {
            key: key.clone(),
            call_id: "call-1".into(),
            tool_name: "deploy".into(),
            status: "success".into(),
            duration_ms: 10,
            output: json!({"receipt":"private"}),
        },
    ];
    let stored = records
        .into_iter()
        .enumerate()
        .map(
            |(sequence, record)| super::super::tool_cycle_journal::StoredCheckpoint {
                sequence: sequence as i64,
                record,
                public_metadata: json!({}),
            },
        )
        .collect::<Vec<_>>();
    let actions = classify_cycle(&frame, &key, &stored).expect("valid replay plan");
    assert!(actions.iter().any(|action| {
        action.label == "deploy"
            && action.effect == "destructive"
            && action.classification == ReplayClassification::Reusable
    }));
}

#[test]
fn replay_stops_on_ambiguous_destructive_effect_and_approval() {
    let frame = source("task", "failed");
    let key = CycleKey {
        session_id: "session".into(),
        turn: 2,
    };
    let records = vec![
        CheckpointRecord::AssistantToolCall {
            key: key.clone(),
            call_id: "call-2".into(),
            tool_name: "publish".into(),
            arguments: json!({}),
        },
        CheckpointRecord::ToolClaim {
            key: key.clone(),
            call_id: "call-2".into(),
            destructive: true,
        },
    ];
    let stored = records
        .into_iter()
        .enumerate()
        .map(
            |(sequence, record)| super::super::tool_cycle_journal::StoredCheckpoint {
                sequence: sequence as i64,
                record,
                public_metadata: json!({}),
            },
        )
        .collect::<Vec<_>>();
    let actions = classify_cycle(&frame, &key, &stored).expect("valid replay plan");
    assert!(actions
        .iter()
        .any(|action| { action.classification == ReplayClassification::ReconciliationRequired }));
    assert_eq!(
        classify_frame(&source("approval", "succeeded")).classification,
        ReplayClassification::HumanGated
    );
}

#[test]
fn successor_preparation_reuses_the_exact_fork_preview_gate() {
    let row = PreviewRow {
        id: Uuid::from_u128(1),
        workflow_run_id: Uuid::from_u128(2),
        node_id: "implement".into(),
        node_kind: "task".into(),
        node_order: 0,
        status: "succeeded".into(),
        definition_hash: format!("sha256:{}", "a".repeat(64)),
        catalog_definition_hash: format!("sha256:{}", "a".repeat(64)),
        input_digest: None,
        output_digest: Some(format!("sha256:{}", "b".repeat(64))),
        end_event_seq: Some(4),
        run_status: "success".into(),
        checkpoint_id: Some(Uuid::from_u128(3)),
        checkpoint_definition_hash: Some(format!("sha256:{}", "a".repeat(64))),
        checkpoint_input_digest: None,
        checkpoint_output_digest: Some(format!("sha256:{}", "b".repeat(64))),
        rewind_point_id: Some(Uuid::from_u128(4)),
        rewind_status: Some("active".into()),
        rewind_content_digest: Some("c".repeat(64)),
        rewind_workspace_generation: Some(7),
        current_workspace_generation: Some(7),
        snapshot_artifact_id: None,
        snapshot_hash: None,
        active_lease_count: 0,
    };
    validate_successor_preview(&row, Uuid::from_u128(3)).expect("matching preview remains allowed");

    let mismatch = validate_successor_preview(&row, Uuid::from_u128(5))
        .expect_err("a different checkpoint cannot cross the mutation gate");
    assert_eq!(mismatch.0, axum::http::StatusCode::CONFLICT);
    assert_eq!(mismatch.1 .0["code"], "frame_operation_preview_refused");
    assert_eq!(
        mismatch.1 .0["refusals"],
        json!(["source_checkpoint_mismatch"])
    );

    let mut drifted = row;
    drifted.current_workspace_generation = Some(8);
    let drift = validate_successor_preview(&drifted, Uuid::from_u128(3))
        .expect_err("workspace generation drift must refuse preparation");
    assert_eq!(
        drift.1 .0["refusals"],
        json!(["workspace_generation_drift"])
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn checkpoint_binding_is_exact_idempotent_and_append_only(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Frame Ops') RETURNING id",
    )
    .bind(format!("frame-ops-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) \
         VALUES($1,'frame-ops','test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let definition_hash = format!("sha256:{}", "a".repeat(64));
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_definition_versions(
               company_id,definition_id,version,source_text,source_hash,
               definition_hash,compiled_ir,created_by)
           VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(format!("sha256:{}", "b".repeat(64)))
    .bind(&definition_hash)
    .bind(SqlxJson(
        json!({"schema":"hsm.company_os.workflow_definition.v2"}),
    ))
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'Frame operation','in_progress',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system,finished_at) \
         VALUES($1,$2,'success','hsm',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let output_digest = format!("sha256:{}", "c".repeat(64));
    let frame_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_frames(
               company_id,workflow_run_id,workflow_task_id,workflow_definition_id,
               workflow_definition_version_id,definition_version,definition_hash,
               node_id,node_kind,node_order,attempt,status,start_event_seq,end_event_seq,
               output_digest,finished_at)
           VALUES($1,$2,$3,$4,$5,1,$6,'implement','task',0,1,'succeeded',1,2,$7,now())
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .bind(definition_id)
    .bind(version_id)
    .bind(&definition_hash)
    .bind(&output_digest)
    .fetch_one(&pool)
    .await
    .unwrap();
    let snapshot_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_snapshots(
               company_id,task_id,run_id,workflow,source_system,version,hash)
           VALUES($1,$2,$3,'frame-ops','test',1,$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind("d".repeat(64))
    .fetch_one(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let first: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_checkpoint_bind($1,$2,NULL,$3,$4,NULL,$5,'tester')",
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(snapshot_id)
    .bind(&definition_hash)
    .bind(&output_digest)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let second: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_checkpoint_bind($1,$2,NULL,$3,$4,NULL,$5,'tester')",
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(snapshot_id)
    .bind(&definition_hash)
    .bind(&output_digest)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(first.0["created"], true);
    assert_eq!(second.0["created"], false);
    tx.commit().await.unwrap();

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events \
         WHERE company_id=$1 AND action='workflow_frame_checkpoint_bound'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 1, "idempotent bind has one governance receipt");
    assert!(
        sqlx::query(
            "UPDATE company_workflow_frame_checkpoints SET created_by='changed' WHERE frame_id=$1"
        )
        .bind(frame_id)
        .execute(&pool)
        .await
        .is_err(),
        "checkpoint bindings remain append-only"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn successor_branch_bind_requires_exact_preparation_receipt(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Successor branch') RETURNING id",
    )
    .bind(format!("successor-branch-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'Successor parent','done',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system,finished_at) \
         VALUES($1,$2,'success','hsm',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .unwrap();
    let preparation_key = format!("sha256:{}", "a".repeat(64));
    let fork_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_forks(\
             company_id,parent_run_id,fork_point_sequence,created_by,successor_preparation_key\
         ) VALUES($1,$2,4,'operator',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(parent_run)
    .bind(&preparation_key)
    .fetch_one(&pool)
    .await
    .unwrap();
    let branch_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_fork_branches(\
             company_id,fork_id,label,workspace_slug,budget_scope\
         ) VALUES($1,$2,'primary','workspace-primary','fork/primary') RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let source_frame_id = Uuid::new_v4();
    let source_checkpoint_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'operator','workflow_frame_successor_fork_prepared',
                    'workflow_frame',$2,$3,'info','system')"#,
    )
    .bind(company_id)
    .bind(source_frame_id.to_string())
    .bind(SqlxJson(json!({
        "schema": "hsm.company_os.workflow_frame_successor_preparation.v1",
        "source_frame_id": source_frame_id,
        "source_workflow_run_id": parent_run,
        "source_checkpoint_id": source_checkpoint_id,
        "source_end_event_seq": 4,
        "preparation_key": preparation_key,
        "fork_id": fork_id,
        "branch_ids": [branch_id],
    })))
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let prepared = super::verify_successor_branch_preparation_tx(
        &mut tx,
        company_id,
        parent_run,
        source_frame_id,
        source_checkpoint_id,
        4,
        branch_id,
    )
    .await
    .expect("exact source-frame preparation should be accepted");
    assert_eq!(prepared.fork_id, fork_id);
    assert!(prepared.source_prepared);
    tx.rollback().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let error = super::verify_successor_branch_preparation_tx(
        &mut tx,
        company_id,
        parent_run,
        Uuid::new_v4(),
        source_checkpoint_id,
        4,
        branch_id,
    )
    .await
    .expect_err("a different source frame must be refused");
    assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
    tx.rollback().await.unwrap();
}
