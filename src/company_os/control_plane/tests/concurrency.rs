use super::*;

async fn add_claimable_task(
    pool: &PgPool,
    fixture: &Fixture,
    bead_id: &str,
    display_number: i32,
) -> Fixture {
    use crate::company_os::bead_correlation::link_bead_to_task;

    let work_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,specification,state,display_number,owner_persona)
           VALUES($1,$2,'Cross-work command identity','open',$3,'control-worker')
           RETURNING id"#,
    )
    .bind(fixture.company_id)
    .bind(format!("Control identity {bead_id}"))
    .bind(display_number)
    .fetch_one(pool)
    .await
    .unwrap();
    link_bead_to_task(
        pool,
        fixture.company_id,
        bead_id,
        work_id,
        "test",
        "control-worker",
    )
    .await
    .unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,origin
           ) VALUES($1,'control-worker','authored_flywheel_bead_evidence_recorded',
                    'bead',$2,'{}','system') RETURNING id"#,
    )
    .bind(fixture.company_id)
    .bind(bead_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_bead_evidence(
               company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,
               gate_summary,capacity_summary,source_revision,recorded_by,receipt_id
           ) VALUES($1,$2,$3,$4,now(),now()+interval '1 hour',
                    '{"all_required_passed":true,"critical":0}',
                    '{"agents":1}',$5,'control-worker',$6)"#,
    )
    .bind(fixture.company_id)
    .bind(bead_id)
    .bind(work_id)
    .bind("e".repeat(64))
    .bind(format!("test:{bead_id}"))
    .bind(receipt_id)
    .execute(pool)
    .await
    .unwrap();
    Fixture {
        company_id: fixture.company_id,
        work_id,
        token: fixture.token.clone(),
    }
}

async fn claim_offer(pool: &PgPool, fixture: &Fixture) -> ActionOffer {
    let (status, body) = get_context(state(pool), fixture, Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result: QueryResultEnvelope = serde_json::from_value(body).unwrap();
    result.allowed_action_offers.into_iter().next().unwrap()
}

fn command(fixture: &Fixture, offer: ActionOffer, command_id: Uuid, key: &str) -> CommandEnvelope {
    CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id,
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: key.into(),
        offer_token: offer.offer_token,
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    }
}

async fn send(pool: &PgPool, fixture: &Fixture, command: CommandEnvelope) -> (StatusCode, Value) {
    request_json(
        state(pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(command).unwrap(),
        Some(&fixture.token),
    )
    .await
}

async fn send_direct_claim(
    pool: &PgPool,
    fixture: &Fixture,
    bead_id: &str,
    key: &str,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/company/companies/{}/flywheel/claim-offers",
            fixture.company_id
        ))
        .header("content-type", "application/json")
        .header(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            &fixture.token,
        )
        .body(Body::from(
            serde_json::to_vec(&json!({
                "task_id":fixture.work_id,
                "bead_id":bead_id,
                "idempotency_key":key,
            }))
            .unwrap(),
        ))
        .unwrap();
    let response = crate::company_os::flywheel_selector::router()
        .with_state(state(pool))
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

fn assert_one_accepts_one_conflicts(results: &[(StatusCode, Value); 2]) {
    assert_eq!(
        results
            .iter()
            .filter(|(status, _)| *status == StatusCode::ACCEPTED)
            .count(),
        1,
        "{results:?}"
    );
    assert_eq!(
        results
            .iter()
            .filter(|(status, _)| *status == StatusCode::CONFLICT)
            .count(),
        1,
        "{results:?}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn cross_work_command_identities_serialize_to_exact_conflicts(pool: PgPool) {
    let first = seed_claimable_work(&pool, "control-v2-command-race").await;
    let second = add_claimable_task(&pool, &first, "control-v2-command-race-2", 2).await;
    let first_command = command(
        &first,
        claim_offer(&pool, &first).await,
        Uuid::new_v4(),
        "shared-cross-work-key",
    );
    let second_command = command(
        &second,
        claim_offer(&pool, &second).await,
        Uuid::new_v4(),
        "shared-cross-work-key",
    );
    let same_key = tokio::join!(
        send(&pool, &first, first_command),
        send(&pool, &second, second_command),
    );
    assert_one_accepts_one_conflicts(&[same_key.0, same_key.1]);

    let third = add_claimable_task(&pool, &first, "control-v2-command-race-3", 3).await;
    let fourth = add_claimable_task(&pool, &first, "control-v2-command-race-4", 4).await;
    let shared_command_id = Uuid::new_v4();
    let third_command = command(
        &third,
        claim_offer(&pool, &third).await,
        shared_command_id,
        "cross-work-command-id-a",
    );
    let fourth_command = command(
        &fourth,
        claim_offer(&pool, &fourth).await,
        shared_command_id,
        "cross-work-command-id-b",
    );
    let same_command_id = tokio::join!(
        send(&pool, &third, third_command),
        send(&pool, &fourth, fourth_command),
    );
    assert_one_accepts_one_conflicts(&[same_command_id.0, same_command_id.1]);

    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_control_commands WHERE company_id=$1)"#,
    )
    .bind(first.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((outbox_count, command_count), (2, 2));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn offer_version_is_compared_after_policy_lock_wait(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-policy-race").await;
    let offer = claim_offer(&pool, &fixture).await;
    let command = command(
        &fixture,
        offer,
        Uuid::new_v4(),
        "control-v2-policy-race-command",
    );

    let mut policy_tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_id FROM company_autonomy_policies WHERE company_id=$1 FOR UPDATE")
        .bind(fixture.company_id)
        .execute(&mut *policy_tx)
        .await
        .unwrap();
    let (response, ()) = tokio::join!(send(&pool, &fixture, command), async {
        let mut reached_policy_wait = false;
        for _ in 0..100 {
            reached_policy_wait = sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM pg_stat_activity
                       WHERE datname=current_database()
                         AND pid<>pg_backend_pid()
                         AND state='active'
                         AND wait_event_type='Lock'
                         AND query LIKE '%company_autonomy_policies%FOR UPDATE%'
                   )"#,
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if reached_policy_wait {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            reached_policy_wait,
            "control command never reached the held policy lock"
        );
        sqlx::query("UPDATE company_autonomy_policies SET daily_budget_usd=20 WHERE company_id=$1")
            .bind(fixture.company_id)
            .execute(&mut *policy_tx)
            .await
            .unwrap();
        policy_tx.commit().await.unwrap();
    });
    assert_eq!(response.0, StatusCode::CONFLICT, "{}", response.1);
    let result: CommandResult = serde_json::from_value(response.1).unwrap();
    assert!(matches!(
        result.reason,
        Some(OutcomeReason::Denial {
            class: DenialReasonClass::StaleVersion,
            ..
        })
    ));

    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_control_commands WHERE company_id=$1)"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((outbox_count, command_count), (0, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn global_command_id_collision_is_a_conflict_not_a_database_error(pool: PgPool) {
    let first = seed_claimable_work(&pool, "control-v2-global-command-a").await;
    let second = seed_claimable_work(&pool, "control-v2-global-command-b").await;
    let shared_command_id = Uuid::new_v4();
    let first_command = command(
        &first,
        claim_offer(&pool, &first).await,
        shared_command_id,
        "global-command-a",
    );
    let second_command = command(
        &second,
        claim_offer(&pool, &second).await,
        shared_command_id,
        "global-command-b",
    );

    let mut command_lock = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind("company_control_command_id")
        .bind(shared_command_id.to_string())
        .execute(&mut *command_lock)
        .await
        .unwrap();

    let first_request = send(&pool, &first, first_command);
    let second_request = send(&pool, &second, second_command);
    tokio::pin!(first_request, second_request);
    tokio::select! {
        result = &mut first_request => panic!("first request bypassed held command lock: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
    }
    tokio::select! {
        result = &mut second_request => panic!("second request bypassed held command lock: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
    }
    let mut waiting_commands = 0_i64;
    for _ in 0..100 {
        waiting_commands = sqlx::query_scalar(
            r#"SELECT count(*)
               FROM pg_stat_activity
               WHERE datname=current_database()
                 AND pid<>pg_backend_pid()
                 AND state='active'
                 AND wait_event_type='Lock'
                 AND query LIKE '%pg_advisory_xact_lock(hashtext($1),hashtext($2))%'"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if waiting_commands >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        waiting_commands, 2,
        "both colliding commands must wait on the held global identity lock"
    );
    command_lock.commit().await.unwrap();

    let results = tokio::join!(&mut first_request, &mut second_request);
    assert_one_accepts_one_conflicts(&[results.0, results.1]);

    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations
                WHERE company_id IN ($1,$2)),
               (SELECT count(*) FROM company_control_commands
                WHERE command_id=$3)"#,
    )
    .bind(first.company_id)
    .bind(second.company_id)
    .bind(shared_command_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((outbox_count, command_count), (1, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn control_and_direct_claims_share_task_key_policy_lock_order(pool: PgPool) {
    let control = seed_claimable_work(&pool, "control-v2-cross-lane-lock").await;
    let direct = add_claimable_task(&pool, &control, "control-v2-cross-lane-lock-direct", 2).await;
    let key = "control-v2-cross-lane-shared-key";
    let control_command = command(
        &control,
        claim_offer(&pool, &control).await,
        Uuid::new_v4(),
        key,
    );

    let mut key_lock = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(control.company_id.to_string())
        .bind(format!("bead_outbox:{key}"))
        .execute(&mut *key_lock)
        .await
        .unwrap();

    let direct_request =
        send_direct_claim(&pool, &direct, "control-v2-cross-lane-lock-direct", key);
    tokio::pin!(direct_request);
    tokio::select! {
        result = &mut direct_request => panic!("direct request bypassed held key lock: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
    }
    let control_request = send(&pool, &control, control_command);
    tokio::pin!(control_request);
    tokio::select! {
        result = &mut control_request => panic!("control request bypassed held key lock: {result:?}"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
    }
    key_lock.commit().await.unwrap();

    let (direct_result, control_result) =
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(&mut direct_request, &mut control_request)
        })
        .await
        .expect("cross-lane claims must not deadlock");
    assert_eq!(direct_result.0, StatusCode::CREATED, "{}", direct_result.1);
    assert_eq!(
        control_result.0,
        StatusCode::CONFLICT,
        "{}",
        control_result.1
    );
    assert_ne!(control_result.0, StatusCode::INTERNAL_SERVER_ERROR);
}
