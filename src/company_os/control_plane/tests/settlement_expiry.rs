use super::*;
use chrono::DateTime;

#[sqlx::test(migrations = "./migrations")]
async fn complete_deadline_crossing_is_replayable_without_effect_or_completion(pool: PgPool) {
    let slug = "control-v2-settle-expiry";
    let fixture = seed_claimable_work(&pool, slug).await;
    let (run_id, bead_id) = super::settlement::stage_close_pending(&pool, &fixture, slug).await;

    let (query_status, query_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(query_status, StatusCode::OK, "{query_body}");
    let query: QueryResultEnvelope = serde_json::from_value(query_body).unwrap();
    assert!(
        query
            .allowed_action_offers
            .iter()
            .any(|offer| offer.binding.operation == ControlOperation::SettleWork)
    );

    // Offer identity is immutable, so insert a separately server-shaped short
    // offer with the exact principal/task/run/version binding. Holding the
    // receipt table lets the application-side check pass, then forces the
    // atomic receipt/outbox CTE to observe the crossed deadline.
    let expires_at = Utc::now() + Duration::seconds(2);
    let (principal_token_id, principal_id, terminal_generation): (Uuid, Uuid, i64) =
        sqlx::query_as(
            r#"SELECT token.id,token.principal_id,task.terminal_generation
               FROM company_principal_tokens token
               JOIN tasks task ON task.company_id=token.company_id AND task.id=$2
               WHERE token.company_id=$1 AND token.token_hash=$3"#,
        )
        .bind(fixture.company_id)
        .bind(fixture.work_id)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&fixture.token))
        .fetch_one(&pool)
        .await
        .unwrap();
    let expiring_token = format!("hsmco_settle_expiring_{}", Uuid::new_v4().simple());
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,run_id,operation,bead_id,terminal_generation,
               expected_versions,input_contract,issued_at,expires_at
           ) VALUES($1,$2,$3,$4,'control-worker',$5,$6,'settle_work',$7,$8,$9,$10,
                    clock_timestamp(),$11)"#,
    )
    .bind(fixture.company_id)
    .bind(token_hash(&expiring_token))
    .bind(principal_token_id)
    .bind(principal_id)
    .bind(fixture.work_id)
    .bind(run_id)
    .bind(&bead_id)
    .bind(terminal_generation)
    .bind(SqlxJson(serde_json::to_value(&query.versions).unwrap()))
    .bind(SqlxJson(json!({"input_type":"settlement"})))
    .bind(expires_at)
    .execute(&pool)
    .await
    .unwrap();
    let mut receipt_lock = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE governance_events IN SHARE MODE")
        .execute(&mut *receipt_lock)
        .await
        .unwrap();

    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: Some(run_id),
        idempotency_key: "control-v2-complete-expiry".into(),
        offer_token: expiring_token,
        command: ControlCommand::SettleWork {
            requested: SettlementRequest::Complete,
            evidence_refs: vec!["receipt:server-attested-completion".into()],
        },
    };
    let command_body = serde_json::to_value(&command).unwrap();
    let request_state = state(&pool);
    let request_token = fixture.token.clone();
    let request_body = command_body.clone();
    let request = tokio::spawn(async move {
        request_json(
            request_state,
            COMPANY_CONTROL_V2_COMMAND_PATH,
            request_body,
            Some(&request_token),
        )
        .await
    });

    let mut reached_receipt_wait = false;
    for _ in 0..100 {
        reached_receipt_wait = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM pg_stat_activity
                   WHERE datname=current_database()
                     AND pid<>pg_backend_pid()
                     AND state='active'
                     AND wait_event_type='Lock'
                     AND query LIKE '%company_runtime_prepare_outbox%'
               )"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if reached_receipt_wait {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        reached_receipt_wait,
        "complete settlement never reached the forced receipt-insert wait"
    );
    let remaining_millis: i64 = sqlx::query_scalar(
        r#"SELECT GREATEST(
               ceil(extract(epoch FROM ($1::timestamptz-clock_timestamp()))*1000),
               0
           )::bigint"#,
    )
    .bind(expires_at)
    .fetch_one(&pool)
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(
        remaining_millis as u64 + 100,
    ))
    .await;
    receipt_lock.commit().await.unwrap();

    let (status, body) = request.await.unwrap();
    assert_eq!(status, StatusCode::GONE, "{body}");
    let result: CommandResult = serde_json::from_value(body.clone()).unwrap();
    result.validate().unwrap();
    assert_eq!(result.status, CommandStatus::Denied);
    assert_eq!(result.effect, EffectState::NoEffect);
    assert!(matches!(
        result.reason,
        Some(OutcomeReason::Denial {
            class: DenialReasonClass::ExpiredOffer,
            ..
        })
    ));

    let (replay_status, replay_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_body,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::GONE, "{replay_body}");
    assert_eq!(replay_body, body);

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_operations
              WHERE company_id=$1 AND operation='close'),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='authored_bead_outbox_prepared')"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
    let projection: (String, String, Option<DateTime<Utc>>, String) = sqlx::query_as(
        r#"SELECT task.state,run.status,run.finished_at,snapshot.run_status
           FROM tasks task
           JOIN agent_runs run ON run.id=$2
           JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
           WHERE task.id=$1"#,
    )
    .bind(fixture.work_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        projection,
        (
            "close_pending".into(),
            "settlement_pending".into(),
            None,
            "settlement_pending".into(),
        )
    );
}
