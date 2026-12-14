use super::*;
use chrono::SubsecRound;
use sqlx::PgPool;

async fn tenant_tx<'a>(pool: &'a PgPool, company_id: Uuid) -> Transaction<'a, Postgres> {
    let mut tx = pool.begin().await.expect("begin tenant transaction");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("set tenant context");
    tx
}

fn episode_transition(
    episode_id: Uuid,
    kind: &str,
    transition: &str,
    expected_version: i64,
    details: Value,
    idempotency_key: &str,
) -> EpisodeTransition {
    EpisodeTransition {
        episode_id,
        transition: transition.into(),
        expected_version,
        kind: kind.into(),
        evidence_as_of: DateTime::<Utc>::from_timestamp(1_700_000_000, 0)
            .expect("fixed episode evidence time"),
        evidence_snapshot: json!({
            "schema":"company_state_snapshot_envelope.v1",
            "databaseSnapshot":"100:100:",
            "sourceStreamHeads":[]
        }),
        prior_regime: None,
        new_regime: None,
        affected_capabilities: vec!["governed_execution".into()],
        attractor_definition_id: None,
        attractor_configuration_version: None,
        minimum_operating_set_definition_id: None,
        minimum_operating_set_configuration_version: None,
        details,
        reason: format!("{kind} {transition}"),
        idempotency_key: idempotency_key.into(),
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn durable_records_are_coherent_reviewed_and_inert(pool: PgPool) {
    let company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Dynamics test')")
        .bind(company_id)
        .bind(format!("dynamics-{company_id}"))
        .execute(&pool)
        .await
        .expect("insert company");
    let approval_owner =
        crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "policy-approver",
            "owner",
        )
        .await;
    let approval_owner_identity: Uuid =
        sqlx::query_scalar("SELECT human_identity_id FROM company_human_memberships WHERE id=$1")
            .bind(approval_owner.membership_id)
            .fetch_one(&pool)
            .await
            .expect("approval owner identity");
    let task_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'Existing work',1)",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("insert pre-existing task");

    let snapshot_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    let mut tx = tenant_tx(&pool, company_id).await;
    let provider = record_provider_snapshot(
        &mut tx,
        company_id,
        "observer",
        ProviderSnapshot {
            snapshot_id,
            evidence_as_of: Utc::now() - chrono::Duration::seconds(5),
            source: "provider-broker".into(),
            observations: vec![
                ProviderObservation {
                    provider_key: "provider-a".into(),
                    health: "healthy".into(),
                    quota: Some(json!({"remaining":10,"unit":"requests"})),
                    details: json!({}),
                },
                ProviderObservation {
                    provider_key: "provider-b".into(),
                    health: "stressed".into(),
                    quota: Some(json!({"remaining":1,"unit":"requests"})),
                    details: json!({"reason":"quota_low"}),
                },
            ],
            idempotency_key: "provider-snapshot-1".into(),
        },
    )
    .await
    .expect("record coherent provider snapshot");
    assert_eq!(provider["providerCount"], 2);

    let collapse_id = Uuid::new_v4();
    let observed_collapse = record_episode(
        &mut tx,
        company_id,
        "observer",
        episode_transition(
            collapse_id,
            "collapse",
            "observe",
            0,
            json!({}),
            "collapse-observe-1",
        ),
    )
    .await
    .expect("observe collapse episode");
    assert_eq!(observed_collapse["status"], "observed");
    let replayed_collapse = record_episode(
        &mut tx,
        company_id,
        "observer",
        episode_transition(
            collapse_id,
            "collapse",
            "observe",
            0,
            json!({}),
            "collapse-observe-1",
        ),
    )
    .await
    .expect("replay collapse observation");
    assert_eq!(replayed_collapse["idempotent"], true);
    record_episode(
        &mut tx,
        company_id,
        "independent-verifier",
        episode_transition(
            collapse_id,
            "collapse",
            "confirm",
            1,
            json!({}),
            "collapse-confirm-1",
        ),
    )
    .await
    .expect("confirm collapse episode");
    record_episode(
        &mut tx,
        company_id,
        "recovery-observer",
        episode_transition(
            collapse_id,
            "collapse",
            "resolve",
            2,
            json!({}),
            "collapse-resolve-1",
        ),
    )
    .await
    .expect("resolve collapse episode");
    let recovery_id = Uuid::new_v4();
    record_episode(
        &mut tx,
        company_id,
        "recovery-observer",
        episode_transition(
            recovery_id,
            "recovery",
            "observe",
            0,
            json!({}),
            "recovery-observe-1",
        ),
    )
    .await
    .expect("observe recovery episode");
    let confirmed_recovery = record_episode(
        &mut tx,
        company_id,
        "independent-verifier",
        episode_transition(
            recovery_id,
            "recovery",
            "confirm",
            1,
            json!({"collapseEpisodeId":collapse_id}),
            "recovery-confirm-1",
        ),
    )
    .await
    .expect("confirm recovery linked to resolved collapse");
    assert_eq!(confirmed_recovery["status"], "confirmed");

    let threshold = record_threshold_crossing(
        &mut tx,
        company_id,
        "observer",
        ThresholdCrossing {
            snapshot_id,
            threshold_owner: "provider-policy".into(),
            threshold_key: "remaining-requests".into(),
            threshold_version: "v3".into(),
            metric: "provider.quota.remaining".into(),
            boundary_semantics: json!({"operator":"<="}),
            observed_value: 1.0,
            boundary_value: 2.0,
            crossing: "crossed_down".into(),
            affected_transition: "provider_capacity_stressed".into(),
            failure_behavior: "advisory".into(),
            source: "provider-broker".into(),
            evidence_as_of: Utc::now() - chrono::Duration::seconds(5),
            idempotency_key: "threshold-crossing-1".into(),
        },
    )
    .await
    .expect("record threshold crossing");
    assert_eq!(threshold["idempotent"], false);

    let output = record_output_attribution(
        &mut tx,
        company_id,
        "observer",
        OutputAttribution {
            output_kind: "decision_brief".into(),
            output_ref: "brief/provider-capacity/1".into(),
            task_id: Some(task_id),
            run_id: None,
            evidence_as_of: Utc::now() - chrono::Duration::seconds(5),
            evidence: json!({"artifactDigest":"sha256:test"}),
            resources: vec![ResourceAttribution {
                resource_kind: "provider".into(),
                resource_ref: "provider-a".into(),
                quantity: Some(12.0),
                unit: Some("requests".into()),
                evidence_ref: "provider-snapshot-1".into(),
                details: json!({}),
            }],
            values: Vec::new(),
            idempotency_key: "output-attribution-1".into(),
        },
    )
    .await
    .expect("record per-output resource attribution");
    assert_eq!(output["idempotent"], false);

    propose_response(
        &mut tx,
        company_id,
        "proposer",
        ResponseProposal {
            proposal_id,
            source_snapshot_id: snapshot_id,
            source_evidence_as_of: Utc::now() - chrono::Duration::seconds(5),
            title: "Protect provider capacity".into(),
            rationale: "Provider quota is stressed".into(),
            expected_effect: json!({"providerHealth":"stabilizes"}),
            rollback_criterion: json!({"providerHealth":"degraded"}),
            observation_window: json!({"durationHours":24}),
            bounded_actions: vec![
                "notify_operator".into(),
                "recommend_provider_failover".into(),
            ],
            idempotency_key: "response-proposal-1".into(),
        },
    )
    .await
    .expect("record proposal");

    let policy_id = Uuid::new_v4();
    // Bind JSON approval and SQL timestamps to the same PostgreSQL precision.
    let now = Utc::now().trunc_subsecs(6);
    let policy_effective_at = now - chrono::Duration::minutes(1);
    let policy_expires_at = now + chrono::Duration::days(30);
    let policy_actions = vec![
        "notify_operator".to_string(),
        "recommend_provider_failover".to_string(),
    ];
    let policy_approval_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO company_approval_requests(
             id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
             request_payload,status,requested_by,decided_by,decided_at,expires_at
           ) VALUES($1,$2,'resilience','high','activate_resilience_response_policy',
                    'company',$3,$4,'approved','policy-author','policy-approver',
                    $5,$6)"#,
    )
    .bind(policy_approval_id)
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "schema":"company_resilience_response_policy_approval.v1",
        "policyId":policy_id,
        "version":1,
        "allowedActions":policy_actions,
        "maxAlertsPerProposal":2,
        "effectiveAt":policy_effective_at,
        "expiresAt":policy_expires_at
    })))
    .bind(policy_effective_at - chrono::Duration::seconds(1))
    .bind(policy_expires_at)
    .execute(&mut *tx)
    .await
    .expect("insert independently approved response policy request");
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'company_approval_decision','company_approval_request',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(&approval_owner.actor)
    .bind(policy_approval_id.to_string())
    .bind(SqlxJson(json!({
        "governance": approval_owner.governance,
        "approval_request_id": policy_approval_id,
        "action_type": "activate_resilience_response_policy",
        "decision": "approve",
        "effect_class": crate::company_os::approval_decisions::RESILIENCE_EFFECT_CLASS,
        "human_authority": {
            "membership_id": approval_owner.membership_id,
            "human_identity_id": approval_owner_identity,
            "role": "owner",
        },
    })))
    .execute(&mut *tx)
    .await
    .expect("record active owner decision evidence");
    let policy = register_response_policy(
        &mut tx,
        company_id,
        "policy-registrar",
        ResponsePolicyRegistration {
            policy_id,
            version: 1,
            approval_request_id: policy_approval_id,
            allowed_actions: policy_actions,
            max_alerts_per_proposal: 2,
            effective_at: policy_effective_at,
            expires_at: policy_expires_at,
            idempotency_key: "response-policy-1".into(),
        },
    )
    .await
    .expect("register separately approved response policy");
    assert_eq!(policy["boundedAuthority"], "operator_alert_only");

    let proposer_review = transition_response(
        &mut tx,
        company_id,
        "proposer",
        ResponseTransition {
            proposal_id,
            expected_version: 1,
            transition: "verify".into(),
            reason: "self review".into(),
            payload: json!({}),
            measurement: None,
            idempotency_key: "response-self-review".into(),
        },
    )
    .await
    .expect_err("proposer cannot independently verify their own response");
    assert_eq!(proposer_review.0, StatusCode::FORBIDDEN);

    for (actor, transition, expected_version) in [
        ("independent-verifier", "verify", 1),
        ("policy-approver", "approve", 2),
        ("activation-recorder", "activate", 3),
    ] {
        let result = transition_response(
            &mut tx,
            company_id,
            actor,
            ResponseTransition {
                proposal_id,
                expected_version,
                transition: transition.into(),
                reason: format!("{transition} evidence accepted"),
                payload: json!({}),
                measurement: None,
                idempotency_key: format!("response-{transition}-1"),
            },
        )
        .await
        .expect("legal response transition");
        assert_eq!(result["executionAuthorityCreated"], false);
    }
    let measured = transition_response(
        &mut tx,
        company_id,
        "measurement-observer",
        ResponseTransition {
            proposal_id,
            expected_version: 4,
            transition: "measure".into(),
            reason: "observation window completed".into(),
            payload: json!({}),
            measurement: Some(ControlMeasurement {
                snapshot_id: Uuid::new_v4(),
                evidence_as_of: Utc::now() - chrono::Duration::seconds(5),
                measures: json!({"providerHealth":"healthy"}),
                rollback_criterion_met: false,
                conclusion: "expected effect observed".into(),
            }),
            idempotency_key: "response-measure-1".into(),
        },
    )
    .await
    .expect("record post-activation measurement");
    assert_eq!(measured["status"], "measured");
    tx.commit().await.expect("commit durable records");

    let authority_rows: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT
            (SELECT count(*) FROM tasks WHERE company_id=$1),
            (SELECT count(*) FROM agent_runs WHERE company_id=$1),
            (SELECT count(*) FROM runtime_policy_versions WHERE company_id=$1),
            (SELECT count(*) FROM company_recovery_execution_outbox WHERE company_id=$1),
            (SELECT count(*) FROM company_resilience_response_action_receipts WHERE company_id=$1),
            (SELECT count(*) FROM company_resilience_operator_alerts WHERE company_id=$1)"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count execution-authority rows");
    assert_eq!(authority_rows, (1, 0, 0, 0, 2, 2));

    let mut read_tx =
        company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
            .await
            .expect("begin coherent read");
    let records = crate::company_os::company_resilience::records::load(&mut read_tx, company_id)
        .await
        .expect("load durable records");
    let episodes = crate::company_os::company_resilience::durable::load(&mut read_tx, company_id)
        .await
        .expect("load durable episodes");
    read_tx.commit().await.expect("commit coherent read");
    assert_eq!(
        crate::company_os::company_resilience::durable::explicit_state(&episodes),
        Some("recovering")
    );
    assert_eq!(
        crate::company_os::company_resilience::records::provider_snapshot(&records)["observations"]
            .as_array()
            .expect("provider observations")
            .len(),
        2
    );
    assert_eq!(
        crate::company_os::company_resilience::records::response_lifecycles(&records)["lifecycles"]
            [0]["status"],
        "measured"
    );
    assert_eq!(
        crate::company_os::company_resilience::records::threshold_history(&records)["crossings"]
            .as_array()
            .expect("threshold crossing history")
            .len(),
        1
    );
    assert_eq!(
        crate::company_os::company_resilience::records::output_attributions(&records)["outputs"][0]
            ["resources"]
            .as_array()
            .expect("per-output resources")
            .len(),
        1
    );

    let foreign_company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Foreign company')")
        .bind(foreign_company_id)
        .bind(format!("foreign-dynamics-{foreign_company_id}"))
        .execute(&pool)
        .await
        .expect("insert foreign company");
    let mut foreign_tx = pool.begin().await.expect("begin foreign tenant read");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *foreign_tx)
        .await
        .expect("assume runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(foreign_company_id)
        .execute(&mut *foreign_tx)
        .await
        .expect("set foreign tenant context");
    let leaked_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_provider_observations WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut *foreign_tx)
    .await
    .expect("read through forced RLS");
    assert_eq!(leaked_rows, 0);
    foreign_tx.rollback().await.expect("rollback foreign read");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_response_cannot_activate_without_a_separate_effective_policy(pool: PgPool) {
    let company_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'No policy')")
        .bind(company_id)
        .bind(format!("no-resilience-policy-{company_id}"))
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = tenant_tx(&pool, company_id).await;
    propose_response(
        &mut tx,
        company_id,
        "proposer",
        ResponseProposal {
            proposal_id,
            source_snapshot_id: Uuid::new_v4(),
            source_evidence_as_of: Utc::now() - chrono::Duration::seconds(1),
            title: "Escalate resilience risk".into(),
            rationale: "An operator must inspect the evidence".into(),
            expected_effect: json!({"operatorAware":true}),
            rollback_criterion: json!({"falsePositive":true}),
            observation_window: json!({"durationHours":1}),
            bounded_actions: vec!["notify_operator".into()],
            idempotency_key: "no-policy-proposal".into(),
        },
    )
    .await
    .unwrap();
    for (actor, transition, version) in [("verifier", "verify", 1), ("approver", "approve", 2)] {
        transition_response(
            &mut tx,
            company_id,
            actor,
            ResponseTransition {
                proposal_id,
                expected_version: version,
                transition: transition.into(),
                reason: format!("{transition} independently"),
                payload: json!({}),
                measurement: None,
                idempotency_key: format!("no-policy-{transition}"),
            },
        )
        .await
        .unwrap();
    }
    let refused = transition_response(
        &mut tx,
        company_id,
        "activator",
        ResponseTransition {
            proposal_id,
            expected_version: 3,
            transition: "activate".into(),
            reason: "attempt activation without policy".into(),
            payload: json!({}),
            measurement: None,
            idempotency_key: "no-policy-activate".into(),
        },
    )
    .await
    .expect_err("activation must fail closed without a separate policy");
    assert_eq!(refused.0, StatusCode::PRECONDITION_FAILED);
    let side_effects: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_resilience_response_action_receipts WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(side_effects, 0);
    tx.rollback().await.unwrap();
}
