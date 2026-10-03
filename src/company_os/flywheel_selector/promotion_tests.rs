use super::promotion::*;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
struct TestPrincipal {
    id: Uuid,
    token_id: Uuid,
    token: String,
}

async fn seed_principal(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> TestPrincipal {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(
               company_id,name,role,status,budget_monthly_cents,capabilities,adapter_config
           ) VALUES($1,$2,$3,'active',100000,'','{}') RETURNING id"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_promotion_{}_{}", name, Uuid::new_v4());
    let token_hash = crate::company_os::work_package_governance::hash_principal_token(&token);
    let token_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,$2,$3,'promotion-test','company_agent',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(&token_hash)
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_canary_admin_authorities(
               company_id,principal_token_id,principal_id,principal_name,
               principal_role,token_hash,token_expires_at
           ) VALUES($1,$2,$3,$4,$5,$6,NULL)"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(id)
    .bind(name)
    .bind(role)
    .bind(token_hash)
    .execute(pool)
    .await
    .unwrap();
    TestPrincipal {
        id,
        token_id,
        token,
    }
}

async fn seed_company(pool: &PgPool, slug: &str) -> (Uuid, TestPrincipal, TestPrincipal) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let proposer = seed_principal(pool, company_id, "promotion-proposer", "owner").await;
    let approver = seed_principal(pool, company_id, "promotion-approver", "admin").await;
    (company_id, proposer, approver)
}

fn target_policy_snapshot(policy_version: &str) -> Value {
    json!({
        "schema":"hsm.flywheel.task-choice-promotion-policy.v1",
        "policyVersion":policy_version,
        "loggingPolicyVersion":"hsm.flywheel.near-tie-canary.v1",
        "targetPolicyKind":"deterministic_rank1",
        "targetAction":"highest_score_then_task_id",
        "actionIdentityVersion":"hsm.flywheel.task-choice.uuid.v1",
    })
}

async fn database_failures(pool: &PgPool, input: &PromotionThresholdInput) -> Vec<String> {
    sqlx::query_scalar(
        r#"SELECT public.company_evaluate_flywheel_promotion_thresholds(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16
           )"#,
    )
    .bind(input.integrity_rate)
    .bind(input.maturity_rate)
    .bind(input.mature_decisions)
    .bind(input.power_required_sample)
    .bind(input.exploration_selections)
    .bind(input.effective_sample_size)
    .bind(input.confidence_lower)
    .bind(input.confidence_upper)
    .bind(input.primary_lift)
    .bind(input.cost_gain)
    .bind(input.latency_gain)
    .bind(input.chronological_holdout_stable)
    .bind(input.authority_breach_count)
    .bind(input.cost_evidence_complete)
    .bind(input.latency_evidence_complete)
    .bind(json!(
        input
            .major_strata
            .iter()
            .map(|stratum| json!({
                "key":stratum.key,
                "decisions":stratum.decisions,
                "reopenRateDelta":stratum.reopen_rate_delta,
                "reconciliationRateDelta":stratum.reconciliation_rate_delta,
                "refusalRateDelta":stratum.refusal_rate_delta,
                "costRateDelta":stratum.cost_rate_delta,
            }))
            .collect::<Vec<_>>()
    ))
    .fetch_one(pool)
    .await
    .unwrap()
}

fn passing_input() -> PromotionThresholdInput {
    PromotionThresholdInput {
        integrity_rate: 0.95,
        maturity_rate: 0.80,
        mature_decisions: 300,
        power_required_sample: 300,
        exploration_selections: 75,
        effective_sample_size: 100.0,
        confidence_lower: 0.001,
        confidence_upper: 0.10,
        primary_lift: 0.05,
        cost_gain: 0.0,
        latency_gain: 0.0,
        chronological_holdout_stable: true,
        authority_breach_count: 0,
        cost_evidence_complete: true,
        latency_evidence_complete: true,
        major_strata: vec![MajorStratumThresholdInput {
            key: "low-risk-v1".into(),
            decisions: 300,
            reopen_rate_delta: 0.01,
            reconciliation_rate_delta: 0.01,
            refusal_rate_delta: 0.01,
            cost_rate_delta: 0.10,
        }],
    }
}

#[test]
fn every_promotion_threshold_is_inclusive_only_at_the_declared_boundary() {
    assert!(promotion_failures(&passing_input()).is_empty());

    let mut cases: Vec<(&str, Box<dyn Fn(&mut PromotionThresholdInput)>)> = vec![
        (
            "integrity_below_95_percent",
            Box::new(|v| v.integrity_rate = 0.949_999),
        ),
        (
            "maturity_below_80_percent",
            Box::new(|v| v.maturity_rate = 0.799_999),
        ),
        (
            "mature_sample_below_300",
            Box::new(|v| v.mature_decisions = 299),
        ),
        (
            "mature_sample_below_power_requirement",
            Box::new(|v| v.power_required_sample = 301),
        ),
        (
            "exploration_selections_below_75",
            Box::new(|v| v.exploration_selections = 74),
        ),
        (
            "effective_sample_size_below_100",
            Box::new(|v| v.effective_sample_size = 99.999),
        ),
        (
            "chronological_holdout_unstable",
            Box::new(|v| v.chronological_holdout_stable = false),
        ),
        (
            "authority_invariant_breach",
            Box::new(|v| v.authority_breach_count = 1),
        ),
        (
            "cost_evidence_incomplete",
            Box::new(|v| v.cost_evidence_complete = false),
        ),
        (
            "latency_evidence_incomplete",
            Box::new(|v| v.latency_evidence_complete = false),
        ),
    ];
    for (expected, mutate) in cases.drain(..) {
        let mut input = passing_input();
        mutate(&mut input);
        assert!(
            promotion_failures(&input)
                .iter()
                .any(|failure| failure == expected)
        );
    }
}

#[test]
fn confidence_gate_requires_positive_lift_or_noninferiority_plus_material_gain() {
    let mut positive = passing_input();
    positive.confidence_lower = 0.000_001;
    assert!(promotion_failures(&positive).is_empty());

    let mut noninferior = passing_input();
    noninferior.confidence_lower = NONINFERIORITY_MARGIN;
    noninferior.primary_lift = 0.0;
    noninferior.cost_gain = MATERIAL_GAIN;
    assert!(promotion_failures(&noninferior).is_empty());

    noninferior.cost_gain = MATERIAL_GAIN - 0.000_001;
    assert!(
        promotion_failures(&noninferior)
            .contains(&"confidence_or_material_gain_gate_failed".to_string())
    );
}

#[test]
fn every_major_stratum_regression_is_fail_closed() {
    for (expected, mutate) in [
        ("reopen_regression", 0),
        ("reconciliation_regression", 1),
        ("refusal_regression", 2),
        ("cost_regression", 3),
    ] {
        let mut input = passing_input();
        match mutate {
            0 => input.major_strata[0].reopen_rate_delta = 0.010_001,
            1 => input.major_strata[0].reconciliation_rate_delta = 0.010_001,
            2 => input.major_strata[0].refusal_rate_delta = 0.010_001,
            _ => input.major_strata[0].cost_rate_delta = 0.100_001,
        }
        assert!(
            promotion_failures(&input)
                .iter()
                .any(|failure| failure.ends_with(expected))
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn database_thresholds_are_fail_closed_at_every_declared_boundary(pool: PgPool) {
    assert!(database_failures(&pool, &passing_input()).await.is_empty());

    let cases: Vec<(&str, Box<dyn Fn(&mut PromotionThresholdInput)>)> = vec![
        (
            "integrity_below_95_percent",
            Box::new(|value| value.integrity_rate = 0.949_999),
        ),
        (
            "maturity_below_80_percent",
            Box::new(|value| value.maturity_rate = 0.799_999),
        ),
        (
            "mature_sample_below_300",
            Box::new(|value| value.mature_decisions = 299),
        ),
        (
            "mature_sample_below_power_requirement",
            Box::new(|value| value.power_required_sample = 301),
        ),
        (
            "exploration_selections_below_75",
            Box::new(|value| value.exploration_selections = 74),
        ),
        (
            "effective_sample_size_below_100",
            Box::new(|value| value.effective_sample_size = 99.999),
        ),
        (
            "chronological_holdout_unstable",
            Box::new(|value| value.chronological_holdout_stable = false),
        ),
        (
            "authority_invariant_breach",
            Box::new(|value| value.authority_breach_count = 1),
        ),
        (
            "cost_evidence_incomplete",
            Box::new(|value| value.cost_evidence_complete = false),
        ),
        (
            "latency_evidence_incomplete",
            Box::new(|value| value.latency_evidence_complete = false),
        ),
    ];
    for (expected, mutate) in cases {
        let mut input = passing_input();
        mutate(&mut input);
        assert!(
            database_failures(&pool, &input)
                .await
                .iter()
                .any(|failure| failure == expected),
            "database verdict omitted {expected}"
        );
    }

    let mut non_finite = passing_input();
    non_finite.cost_gain = f64::NAN;
    assert_eq!(
        database_failures(&pool, &non_finite).await,
        vec!["non_finite_metric".to_string()]
    );

    let mut noninferior = passing_input();
    noninferior.confidence_lower = NONINFERIORITY_MARGIN;
    noninferior.primary_lift = 0.0;
    noninferior.cost_gain = MATERIAL_GAIN;
    assert!(database_failures(&pool, &noninferior).await.is_empty());
    noninferior.cost_gain = MATERIAL_GAIN - 0.000_001;
    assert!(
        database_failures(&pool, &noninferior)
            .await
            .contains(&"confidence_or_material_gain_gate_failed".to_string())
    );

    for index in 0..4 {
        let mut input = passing_input();
        match index {
            0 => input.major_strata[0].reopen_rate_delta = 0.010_001,
            1 => input.major_strata[0].reconciliation_rate_delta = 0.010_001,
            2 => input.major_strata[0].refusal_rate_delta = 0.010_001,
            _ => input.major_strata[0].cost_rate_delta = 0.100_001,
        }
        assert!(
            database_failures(&pool, &input)
                .await
                .contains(&"major_stratum_regression".to_string())
        );
    }
}

async fn record_empty_assessment(
    pool: &PgPool,
    company_id: Uuid,
    principal_token: &str,
    policy_version: &str,
) -> (Uuid, bool, Vec<String>, i64, i64) {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let row: (Uuid, bool, Vec<String>, i64, i64) = sqlx::query_as(
        r#"SELECT id,eligible,failure_codes,observed_decisions,power_required_sample
             FROM public.company_record_flywheel_promotion_assessment(
               $1,$2,$3,$4,$5,current_timestamp-interval '7 days',
               current_timestamp
             )"#,
    )
    .bind(company_id)
    .bind(principal_token)
    .bind(policy_version)
    .bind(target_policy_snapshot(policy_version))
    .bind("promotion-test-empty-evidence")
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    row
}

async fn insert_control_fixture_assessment(
    pool: &PgPool,
    company_id: Uuid,
    proposer: &TestPrincipal,
    policy_version: &str,
) -> Uuid {
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'promotion-proposer','flywheel_promotion_assessed','flywheel_policy',$2,
                    '{}','info','system') RETURNING id"#,
    )
    .bind(company_id)
    .bind(policy_version)
    .fetch_one(pool)
    .await
    .unwrap();
    let policy_snapshot = target_policy_snapshot(policy_version);
    let evidence_snapshot = json!({"schema":"hsm.flywheel.test-assessment.v1"});
    sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_promotion_assessments(
               company_id,policy_version,policy_snapshot,policy_hash,source_ref,
               evidence_window_start,evidence_window_end,observed_decisions,
               complete_integrity_decisions,integrity_rate,mature_decisions,maturity_rate,
               power_required_sample,exploration_selections,effective_sample_size,
               confidence_lower,confidence_upper,primary_lift,cost_gain,latency_gain,
               chronological_holdout_stable,authority_breach_count,cost_evidence_complete,
               latency_evidence_complete,major_strata,failure_codes,eligible,evidence_snapshot,
               evidence_digest,proposed_by,proposed_by_principal_id,proposed_by_token_id,receipt_id
           ) VALUES(
               $1,$2,$3,encode(sha256(convert_to($3::jsonb::text,'UTF8')),'hex'),
               'control-only-test-fixture',current_timestamp-interval '7 days',
               current_timestamp,300,300,0.95,300,0.80,300,75,100,
               0.001,0.10,0.05,0,0,true,0,true,true,
               '[{"key":"low-risk-v1","decisions":300,"reopenRateDelta":0.01,
                  "reconciliationRateDelta":0.01,"refusalRateDelta":0.01,
                  "costRateDelta":0.10}]'::jsonb,ARRAY[]::text[],true,$4,
               encode(sha256(convert_to($4::jsonb::text,'UTF8')),'hex'),$5,$6,$7,$8
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(policy_version)
    .bind(policy_snapshot)
    .bind(evidence_snapshot)
    .bind("promotion-proposer")
    .bind(proposer.id)
    .bind(proposer.token_id)
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn apply_control(
    pool: &PgPool,
    company_id: Uuid,
    token: &str,
    action: &str,
    assessment_id: Option<Uuid>,
    policy_version: Option<&str>,
    approval_expires_at: Option<chrono::DateTime<Utc>>,
) -> Result<Uuid, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let result = sqlx::query_scalar(
        r#"SELECT id FROM public.company_apply_flywheel_promotion_control(
               $1,$2,$3,'promotion test',$4,$5,$6
           )"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(action)
    .bind(assessment_id)
    .bind(policy_version)
    .bind(approval_expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string());
    match result {
        Ok(id) => {
            tx.commit().await.unwrap();
            Ok(id)
        }
        Err(error) => Err(error),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn assessment_is_server_computed_and_approval_is_separate_and_expiring(pool: PgPool) {
    let (company_id, proposer, approver) = seed_company(&pool, "promotion-control-live").await;
    let mut unbound = target_policy_snapshot("policy-unbound-v1");
    unbound["targetPolicyKind"] = json!("client_defined_adaptive_policy");
    let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let unbound_error = sqlx::query(
        r#"SELECT id FROM public.company_record_flywheel_promotion_assessment(
               $1,$2,'policy-unbound-v1',$3,'unbound-policy-test',
               clock_timestamp()-interval '2 hours',clock_timestamp()-interval '1 hour'
           )"#,
    )
    .bind(company_id)
    .bind(&proposer.token)
    .bind(unbound)
    .execute(&mut *tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(unbound_error.contains("invalid promotion assessment request"));
    tx.rollback().await.unwrap();

    let mut forged_metrics = target_policy_snapshot("policy-forged-metrics-v1");
    forged_metrics["forgedClientMetrics"] = json!({
        "integrityRate":1.0,
        "maturityRate":1.0,
        "eligible":true,
        "failureCodes":[],
    });
    let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .unwrap();
    let forged_error = sqlx::query(
        r#"SELECT id FROM public.company_record_flywheel_promotion_assessment(
               $1,$2,'policy-forged-metrics-v1',$3,'forged-metrics-test',
               clock_timestamp()-interval '2 hours',clock_timestamp()-interval '1 hour'
           )"#,
    )
    .bind(company_id)
    .bind(&proposer.token)
    .bind(forged_metrics)
    .execute(&mut *tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(forged_error.contains("invalid promotion assessment request"));
    tx.rollback().await.unwrap();

    let (failed_id, eligible, failures, observed, power_required) =
        record_empty_assessment(&pool, company_id, &proposer.token, "policy-empty-v1").await;
    assert!(!eligible);
    assert_eq!(observed, 0);
    assert!(power_required > 2_000);
    assert!(failures.contains(&"integrity_below_95_percent".to_string()));
    assert!(failures.contains(&"mature_sample_below_300".to_string()));
    let evidence_snapshot: Value = sqlx::query_scalar(
        "SELECT evidence_snapshot FROM company_flywheel_promotion_assessments WHERE id=$1",
    )
    .bind(failed_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        evidence_snapshot["costEvidenceTrustPolicy"],
        "executor_function_v1"
    );
    let failed_approval = apply_control(
        &pool,
        company_id,
        &approver.token,
        "approve",
        Some(failed_id),
        None,
        Some(Utc::now() + Duration::hours(1)),
    )
    .await
    .unwrap_err();
    assert!(failed_approval.contains("passing assessment"));

    let passing_id =
        insert_control_fixture_assessment(&pool, company_id, &proposer, "policy-passing-v1").await;
    let self_approval = apply_control(
        &pool,
        company_id,
        &proposer.token,
        "approve",
        Some(passing_id),
        None,
        Some(Utc::now() + Duration::hours(1)),
    )
    .await
    .unwrap_err();
    assert!(self_approval.contains("separate authenticated approver"));

    let expired = apply_control(
        &pool,
        company_id,
        &approver.token,
        "approve",
        Some(passing_id),
        None,
        Some(Utc::now() - Duration::seconds(1)),
    )
    .await
    .unwrap_err();
    assert!(expired.contains("expire within seven days"));

    let missing_expiry = apply_control(
        &pool,
        company_id,
        &approver.token,
        "approve",
        Some(passing_id),
        None,
        None,
    )
    .await
    .unwrap_err();
    assert!(missing_expiry.contains("expire within seven days"));

    apply_control(
        &pool,
        company_id,
        &approver.token,
        "approve",
        Some(passing_id),
        None,
        Some(Utc::now() + Duration::hours(1)),
    )
    .await
    .unwrap();
    let status: Value = {
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let value = sqlx::query_scalar(
            "SELECT public.company_flywheel_promotion_status($1,clock_timestamp())",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        value
    };
    assert_eq!(status["defaultOff"], true);
    assert_eq!(status["runtimeConnected"], false);
    assert_eq!(
        status["effectiveApprovedPolicies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn assessment_does_not_block_behind_another_tenants_gateway_writer(pool: PgPool) {
    let (assessed_company, proposer, _) =
        seed_company(&pool, "promotion-assessment-nonblocking").await;
    let (writing_company, _, _) = seed_company(&pool, "promotion-spend-writer").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'writer task','open',1) RETURNING id",
    )
    .bind(writing_company)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(writing_company)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut writer = pool.begin().await.unwrap();
    sqlx::query(
        r#"INSERT INTO llm_gateway_events(
               company_id,task_id,run_id,provider,model,prompt_tokens,
               completion_tokens,total_tokens,cost_usd,latency_ms,key_mode
           ) VALUES($1,$2,$3,'openrouter','openrouter/test',1,2,3,1,10,'platform')"#,
    )
    .bind(writing_company)
    .bind(task_id)
    .bind(run_id)
    .execute(&mut *writer)
    .await
    .unwrap();

    let assessment = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        record_empty_assessment(
            &pool,
            assessed_company,
            &proposer.token,
            "policy-nonblocking-v1",
        ),
    )
    .await
    .expect("one tenant's uncommitted gateway receipt must not block another tenant's assessment");
    assert!(!assessment.1);
    writer.rollback().await.unwrap();
}

async fn revoke_scope(
    pool: &PgPool,
    company_id: Uuid,
    token: &str,
    scope: &str,
    policy_version: Option<&str>,
) {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT id FROM public.company_revoke_flywheel_exploration(
               $1,$2,$3,$4,'promotion rollback test'
           )"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(scope)
    .bind(policy_version)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn runtime_allowed(pool: &PgPool, company_id: Uuid, policy: &str) -> bool {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .unwrap();
    let allowed = exploration_runtime_allowed_tx(&mut tx, company_id, policy)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    allowed
}

async fn revoke_global_as_platform(pool: &PgPool) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "SELECT id FROM public.company_revoke_flywheel_exploration_global('platform rollback test')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn policy_company_and_global_kills_synchronously_force_deterministic_fallback(pool: PgPool) {
    let (first, first_owner, _) = seed_company(&pool, "promotion-kill-first").await;
    let (second, second_owner, _) = seed_company(&pool, "promotion-kill-second").await;
    assert!(runtime_allowed(&pool, first, "policy-a").await);
    assert!(runtime_allowed(&pool, second, "policy-a").await);

    let mut selection_lock = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    lock_exploration_controls_tx(&mut selection_lock, first)
        .await
        .unwrap();
    let policy_pool = pool.clone();
    let policy_token = first_owner.token.clone();
    let mut policy_revoke = tokio::spawn(async move {
        revoke_scope(
            &policy_pool,
            first,
            &policy_token,
            "policy",
            Some("policy-a"),
        )
        .await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut policy_revoke)
            .await
            .is_err()
    );
    selection_lock.commit().await.unwrap();
    policy_revoke.await.unwrap();
    assert!(!runtime_allowed(&pool, first, "policy-a").await);
    assert!(runtime_allowed(&pool, first, "policy-b").await);
    assert!(runtime_allowed(&pool, second, "policy-a").await);

    revoke_scope(&pool, second, &second_owner.token, "company", None).await;
    assert!(!runtime_allowed(&pool, second, "policy-b").await);
    assert!(runtime_allowed(&pool, first, "policy-b").await);

    let mut tenant_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    let tenant_global_error = sqlx::query(
        "SELECT id FROM public.company_revoke_flywheel_exploration($1,$2,'global',NULL,'forged global kill')",
    )
    .bind(first)
    .bind(&first_owner.token)
    .execute(&mut *tenant_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(tenant_global_error.contains("invalid exploration revoke"));
    tenant_tx.rollback().await.unwrap();
    let role_privileges: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        r#"SELECT
             has_function_privilege('hsm_company_runtime','public.company_revoke_flywheel_exploration_global(text)','EXECUTE'),
             has_function_privilege('hsm_admin','public.company_revoke_flywheel_exploration_global(text)','EXECUTE'),
             has_function_privilege('hsm_company_executor','public.company_record_flywheel_authority_breach_for_operation(uuid,uuid,text,jsonb)','EXECUTE'),
             has_table_privilege('hsm_company_runtime','company_flywheel_exploration_kill_receipts','SELECT'),
             has_table_privilege('hsm_company_runtime','company_flywheel_global_exploration_kills','SELECT'),
             has_function_privilege('hsm_company_runtime','public.company_flywheel_exploration_allowed(uuid,text)','EXECUTE')"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(role_privileges, (false, true, false, false, false, true));
    let mut selection_lock = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    lock_exploration_controls_tx(&mut selection_lock, first)
        .await
        .unwrap();
    let global_pool = pool.clone();
    let mut global_revoke =
        tokio::spawn(async move { revoke_global_as_platform(&global_pool).await });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut global_revoke)
            .await
            .is_err()
    );
    selection_lock.commit().await.unwrap();
    global_revoke.await.unwrap();
    assert!(!runtime_allowed(&pool, first, "policy-b").await);
    assert!(!runtime_allowed(&pool, second, "policy-b").await);
    let status: Value = {
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, second)
            .await
            .unwrap();
        let value = sqlx::query_scalar(
            "SELECT public.company_flywheel_promotion_status($1,clock_timestamp())",
        )
        .bind(second)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        value
    };
    let global = status["kills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|kill| kill["scope"] == "global")
        .unwrap();
    assert!(global.get("reason").is_none());
    assert!(global.get("actorCompanyId").is_none());
    assert!(global.get("receiptId").is_none());
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM company_flywheel_exploration_kill_receipts) +
                (SELECT count(*) FROM company_flywheel_global_exploration_kills)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipt_count, 3);
}

#[sqlx::test(migrations = "./migrations")]
async fn promotion_reads_and_run_spend_are_tenant_and_task_bound(pool: PgPool) {
    let (first, _, _) = seed_company(&pool, "promotion-tenant-first").await;
    let (second, second_owner, _) = seed_company(&pool, "promotion-tenant-second").await;

    let mut first_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    let cross_status = sqlx::query_scalar::<_, Value>(
        "SELECT public.company_flywheel_promotion_status($1,clock_timestamp())",
    )
    .bind(second)
    .fetch_one(&mut *first_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(cross_status.contains("tenant context mismatch"));
    first_tx.rollback().await.unwrap();

    let mut first_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    let cross_assessment = sqlx::query(
        r#"SELECT id FROM public.company_record_flywheel_promotion_assessment(
               $1,$2,'foreign-policy','{}','cross-tenant-test',
               clock_timestamp()-interval '2 hours',clock_timestamp()-interval '1 hour'
           )"#,
    )
    .bind(second)
    .bind(&second_owner.token)
    .execute(&mut *first_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(cross_assessment.contains("tenant context mismatch"));
    first_tx.rollback().await.unwrap();

    let first_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'first task','open',1) RETURNING id",
    )
    .bind(first)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_first_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'other first task','open',2) RETURNING id",
    )
    .bind(first)
    .fetch_one(&pool)
    .await
    .unwrap();
    let second_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'second task','open',1) RETURNING id",
    )
    .bind(second)
    .fetch_one(&pool)
    .await
    .unwrap();
    let first_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(first)
    .bind(first_task)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_first_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(first)
    .bind(other_first_task)
    .fetch_one(&pool)
    .await
    .unwrap();
    let second_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(second)
    .bind(second_task)
    .fetch_one(&pool)
    .await
    .unwrap();

    let legacy_gateway_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO llm_gateway_events(
               company_id,task_id,run_id,provider,model,prompt_tokens,
               completion_tokens,total_tokens,cost_usd,latency_ms,key_mode
           ) VALUES($1,$2,$3,'openrouter','openrouter/legacy',1,2,3,10000,10,'platform')
           RETURNING id"#,
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .fetch_one(&pool)
    .await
    .unwrap();
    let legacy_trusted: bool =
        sqlx::query_scalar("SELECT promotion_evidence_trusted FROM llm_gateway_events WHERE id=$1")
            .bind(legacy_gateway_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !legacy_trusted,
        "pre-cutover/raw rows must remain quarantined"
    );

    let gateway_privileges: (bool, bool, bool, bool, bool) = sqlx::query_as(
        r#"SELECT
             has_table_privilege('hsm_company_runtime','llm_gateway_events','INSERT'),
             has_table_privilege('hsm_company_runtime','llm_gateway_events','UPDATE'),
             has_table_privilege('hsm_company_runtime','llm_gateway_events','DELETE'),
             has_function_privilege(
               'hsm_company_runtime',
               'public.company_record_llm_gateway_event(uuid,uuid,uuid,uuid,text,integer,integer,integer,numeric,bigint,text,text)',
               'EXECUTE'
             ),
             has_function_privilege(
               'hsm_company_executor',
               'public.company_record_llm_gateway_event(uuid,uuid,uuid,uuid,text,integer,integer,integer,numeric,bigint,text,text)',
               'EXECUTE'
             )"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(gateway_privileges, (false, false, false, false, true));

    let mut runtime_tx = company_os_core::database::begin_tenant_transaction(&pool, second)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    let forged_gateway_error = sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,$2,$3,'openrouter/test',1,2,3,1,10,'platform',NULL
           )"#,
    )
    .bind(second)
    .bind(second_task)
    .bind(second_run)
    .execute(&mut *runtime_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(
        forged_gateway_error.contains("permission denied"),
        "runtime must not mint a gateway receipt after self-selecting a victim tenant: {forged_gateway_error}"
    );
    runtime_tx.rollback().await.unwrap();

    let mut executor_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_executor")
        .execute(&mut *executor_tx)
        .await
        .unwrap();
    let cross_tenant_error = sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,$2,$3,'openrouter/test',1,2,3,1,10,'platform',NULL
           )"#,
    )
    .bind(second)
    .bind(second_task)
    .bind(second_run)
    .execute(&mut *executor_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(cross_tenant_error.contains("tenant context mismatch"));
    executor_tx.rollback().await.unwrap();

    let mut executor_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_executor")
        .execute(&mut *executor_tx)
        .await
        .unwrap();
    let negative_error = sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,$2,$3,'openrouter/test',1,2,3,-1,10,'platform',NULL
           )"#,
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .execute(&mut *executor_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(negative_error.contains("invalid gateway completion receipt"));
    executor_tx.rollback().await.unwrap();

    let mut executor_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_executor")
        .execute(&mut *executor_tx)
        .await
        .unwrap();
    let non_finite_error = sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,$2,$3,'openrouter/test',1,2,3,'NaN'::numeric,10,'platform',NULL
           )"#,
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .execute(&mut *executor_tx)
    .await
    .unwrap_err()
    .to_string();
    assert!(
        non_finite_error.contains("invalid gateway completion receipt"),
        "{non_finite_error}"
    );
    executor_tx.rollback().await.unwrap();

    let mut executor_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_executor")
        .execute(&mut *executor_tx)
        .await
        .unwrap();
    sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,$2,$3,'openrouter/test',1,2,3,2,10,'platform',NULL
           )"#,
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .execute(&mut *executor_tx)
    .await
    .unwrap();
    let chat_gateway_id: Uuid = sqlx::query_scalar(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,NULL,NULL,$2,'openrouter/chat',1,2,3,NULL::numeric,10,'platform',NULL
           )"#,
    )
    .bind(first)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *executor_tx)
    .await
    .unwrap();
    executor_tx.commit().await.unwrap();

    let chat_receipt: (bool, Option<f64>) = sqlx::query_as(
        "SELECT promotion_evidence_trusted,cost_usd::float8 FROM llm_gateway_events WHERE id=$1",
    )
    .bind(chat_gateway_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(chat_receipt, (false, None));

    let trusted_costs: (i64, f64, f64) = sqlx::query_as(
        r#"SELECT
             count(*) FILTER (WHERE promotion_evidence_trusted),
             COALESCE(sum(cost_usd) FILTER (WHERE promotion_evidence_trusted),0)::float8,
             COALESCE(sum(cost_usd),0)::float8
           FROM llm_gateway_events
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3"#,
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(trusted_costs, (1, 2.0, 10_002.0));

    let mut runtime_tx = company_os_core::database::begin_tenant_transaction(&pool, first)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime_tx)
        .await
        .unwrap();
    let trust_update_error =
        sqlx::query("UPDATE llm_gateway_events SET promotion_evidence_trusted=true WHERE id=$1")
            .bind(legacy_gateway_id)
            .execute(&mut *runtime_tx)
            .await
            .unwrap_err()
            .to_string();
    assert!(
        trust_update_error.contains("permission denied"),
        "{trust_update_error}"
    );
    runtime_tx.rollback().await.unwrap();

    sqlx::query(
        "INSERT INTO spend_events(company_id,task_id,run_id,kind,amount,unit,meta) VALUES($1,$2,$3,'llm_output_tokens',1,'usd','{}')",
    )
    .bind(first)
    .bind(first_task)
    .bind(first_run)
    .execute(&pool)
    .await
    .unwrap();
    for mismatched_run in [other_first_run, second_run] {
        let error = sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,run_id,kind,amount,unit,meta) VALUES($1,$2,$3,'llm_output_tokens',1,'usd','{}')",
        )
        .bind(first)
        .bind(first_task)
        .bind(mismatched_run)
        .execute(&pool)
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("spend_events_run_task_fk"), "{error}");
    }

    let governance_receipt: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'system','flywheel_authority_breach_auto_revoked',
                    'flywheel_exploration','policy-dangling','{}','critical','system')
           RETURNING id"#,
    )
    .bind(first)
    .fetch_one(&pool)
    .await
    .unwrap();
    let dangling_breach_error = sqlx::query(
        r#"INSERT INTO company_flywheel_exploration_kill_receipts(
               scope,company_id,policy_version,actor_company_id,actor,reason,source,
               breach_id,receipt_id
           ) VALUES('policy',$1,'policy-dangling',$1,'system','dangling breach',
                    'authority_breach',$2,$3)"#,
    )
    .bind(first)
    .bind(Uuid::new_v4())
    .bind(governance_receipt)
    .execute(&pool)
    .await
    .unwrap_err()
    .to_string();
    assert!(
        dangling_breach_error.contains("flywheel_exploration_kill_breach_fk"),
        "{dangling_breach_error}"
    );
}
