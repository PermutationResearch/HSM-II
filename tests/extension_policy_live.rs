use chrono::Duration;
use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, EffectClass, ExtensionEffect, ExtensionEffectState,
    ExtensionResourceScope, EXTENSION_EFFECT_SCHEMA,
};
use hsm_api_contract::extension_policy::{
    ExtensionPolicyAdvice, ExtensionPolicyAdviceDecision, EXTENSION_POLICY_ADVICE_SCHEMA,
};
use hyper_stigmergy::company_os::{extension_effects, extension_policy, extension_trust};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

async fn migrate_reviewed_snapshot(pool: &PgPool) {
    let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
        .expect("HSM_COMMITTED_MIGRATIONS_DIR must name a reviewed migration snapshot");
    sqlx::migrate::Migrator::new(std::path::Path::new(&migrations))
        .await
        .unwrap()
        .run(pool)
        .await
        .unwrap();
}

fn manifest(human_approval: &str) -> Value {
    json!({
        "apiVersion": "hsm.extension.manifest.v1",
        "kind": "Extension",
        "metadata": {
            "id": "acme.salesforce",
            "version": "2.1.0",
            "publisher": "acme",
            "digest": format!("sha256:{}", "a".repeat(64))
        },
        "spec": {
            "type": "connector",
            "protocol": "https",
            "entrypoint": "https://connector.example.test/hsm",
            "capabilities": [{
                "id": "crm.customer.update",
                "effect": "external_mutation",
                "idempotencyRequired": true,
                "verificationRequired": true
            }],
            "permissions": {},
            "governance": {
                "humanApproval": human_approval,
                "idempotency": "required",
                "verification": "required",
                "receipts": true
            }
        }
    })
}

async fn authority_with_tenant_policy(
    pool: &PgPool,
    human_approval: &str,
    task: Option<(&str, bool)>,
    provision_tenant_policy: bool,
) -> (
    Uuid,
    extension_trust::CapabilityTokenContext,
    CapabilityToken,
) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("extension-policy-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .unwrap();
    let manifest = manifest(human_approval);
    let hash = extension_trust::canonical_manifest_hash(&manifest);
    let staged =
        extension_trust::register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .unwrap();
    extension_trust::grant_capabilities(pool, company_id, staged.id, &["crm.customer.update"])
        .await
        .unwrap();
    extension_trust::transition_extension(pool, company_id, staged.id, "reviewed", None)
        .await
        .unwrap();
    extension_trust::transition_extension(pool, company_id, staged.id, "trusted", Some("operator"))
        .await
        .unwrap();
    let task_id = if let Some((state, requires_human)) = task {
        Some(
            sqlx::query_scalar(
                r#"INSERT INTO tasks(
                       company_id,title,state,requires_human,display_number,
                       goal_ancestry,step_policy
                   ) VALUES ($1,$2,$3,$4,1,'[]'::jsonb,'{}'::jsonb)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(format!("extension policy task {}", Uuid::new_v4()))
            .bind(state)
            .bind(requires_human)
            .fetch_one(pool)
            .await
            .unwrap(),
        )
    } else {
        None
    };
    let context = extension_trust::CapabilityTokenContext {
        company_id,
        principal_id: Uuid::new_v4(),
        task_id,
        run_id: None,
    };
    let token = extension_trust::mint_capability_token(
        pool,
        staged.id,
        context,
        &[CapabilityGrant {
            capability: "crm.customer.update".into(),
            effect: EffectClass::ExternalMutation,
            resources: vec![ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "customer-1".into(),
            }],
        }],
        Duration::minutes(5),
    )
    .await
    .unwrap();
    if provision_tenant_policy {
        extension_policy::record_tenant_effect_policy(
            pool,
            company_id,
            "crm.customer.update",
            EffectClass::ExternalMutation,
            hsm_api_contract::extension_policy::AuthoritativePolicyDecision::Allow,
            None,
            "operator",
            "test tenant policy",
        )
        .await
        .unwrap();
    }
    (staged.id, context, token)
}

async fn authority(
    pool: &PgPool,
    human_approval: &str,
    task: Option<(&str, bool)>,
) -> (
    Uuid,
    extension_trust::CapabilityTokenContext,
    CapabilityToken,
) {
    authority_with_tenant_policy(pool, human_approval, task, true).await
}

fn prepared(context: extension_trust::CapabilityTokenContext) -> ExtensionEffect {
    ExtensionEffect {
        schema: EXTENSION_EFFECT_SCHEMA.into(),
        extension_id: "acme.salesforce".into(),
        extension_version: "2.1.0".into(),
        company_id: context.company_id,
        task_id: context.task_id,
        run_id: context.run_id,
        invocation_id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        capability: "crm.customer.update".into(),
        effect: EffectClass::ExternalMutation,
        resource: ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "customer-1".into(),
        },
        state: ExtensionEffectState::Prepared,
        idempotency_key: "customer-update-1".into(),
        input_digest: format!("sha256:{}", "a".repeat(64)),
        external_reference: None,
        prepared_effect: json!({"customer_id": "digest-only-in-receipt"}),
        verification: json!({}),
        failure: json!({}),
        occurred_at: chrono::Utc::now(),
    }
}

async fn policy_input_digest(
    pool: &PgPool,
    context: extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    effect: &ExtensionEffect,
) -> String {
    let mut tx = pool.begin().await.unwrap();
    let digest = extension_policy::compose_effect_policy_input_tx(
        &mut tx,
        context,
        extension_row_id,
        effect,
    )
    .await
    .unwrap()
    .input
    .canonical_digest()
    .unwrap();
    tx.rollback().await.unwrap();
    digest
}

fn advice(
    input_digest: String,
    policy_extension_id: &str,
    decision: ExtensionPolicyAdviceDecision,
    reason_codes: &[&str],
) -> ExtensionPolicyAdvice {
    ExtensionPolicyAdvice {
        schema: EXTENSION_POLICY_ADVICE_SCHEMA.into(),
        policy_extension_id: policy_extension_id.into(),
        policy_extension_version: "2.1.0".into(),
        input_digest,
        decision,
        reason_codes: reason_codes.iter().map(|reason| (*reason).into()).collect(),
    }
}

#[sqlx::test(migrations = false)]
async fn required_manifest_approval_refuses_before_effect_rows(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "always", None).await;
    let effect = prepared(context);
    let operation_id = effect.operation_id;

    let error = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &[],
        effect,
    )
    .await
    .expect_err("unbound required approval must refuse prepare");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Refused(_)
    ));
    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1)"#,
    )
    .bind(context.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
    let receipt: Value = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
            WHERE company_id=$1
              AND action='authored_extension_effect_policy_refused'
              AND subject_id=$2"#,
    )
    .bind(context.company_id)
    .bind(operation_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipt["policy_decision"], "require_human_approval");
    assert_eq!(receipt["raw_effect_data_excluded"], true);
}

#[sqlx::test(migrations = false)]
async fn allowed_prepare_persists_complete_policy_identity(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let operation = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &[],
        prepared(context),
    )
    .await
    .unwrap();
    let stored: (String, String, String) = sqlx::query_as(
        r#"SELECT policy_input_digest,policy_advice_digest,policy_result_digest
             FROM company_extension_effect_operations
            WHERE company_id=$1 AND operation_id=$2"#,
    )
    .bind(context.company_id)
    .bind(operation.envelope.operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for digest in [&stored.0, &stored.1, &stored.2] {
        assert!(digest.starts_with("sha256:"));
    }
    let receipt: Value =
        sqlx::query_scalar("SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2")
            .bind(context.company_id)
            .bind(operation.latest_receipt_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(receipt["policy_input_digest"], stored.0);
    assert_eq!(receipt["policy_advice_digest"], stored.1);
    assert_eq!(receipt["policy_result_digest"], stored.2);
}

#[sqlx::test(migrations = false)]
async fn runtime_prepare_requires_executor_issued_single_use_authorization(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let effect = prepared(context);
    let challenge = extension_policy::create_effect_policy_challenge(
        &pool,
        context,
        extension_row_id,
        &token,
        &effect,
    )
    .await
    .unwrap();
    extension_policy::bind_effect_policy_advice(
        &pool,
        context,
        extension_row_id,
        &token,
        challenge.challenge_id,
        &[],
    )
    .await
    .unwrap();
    let authorization = extension_policy::authorize_effect_policy(
        &pool,
        context,
        extension_row_id,
        &token,
        challenge.challenge_id,
        &[],
        None,
    )
    .await
    .unwrap();
    let operation = extension_effects::prepare_effect_operation_with_authorization(
        &pool,
        context,
        extension_row_id,
        &token,
        authorization.authorization_id,
        effect.clone(),
    )
    .await
    .unwrap();
    assert_eq!(operation.envelope.operation_id, effect.operation_id);

    let replay = extension_effects::prepare_effect_operation_with_authorization(
        &pool,
        context,
        extension_row_id,
        &token,
        authorization.authorization_id,
        effect,
    )
    .await
    .expect("an exact host replay returns the existing operation without re-consuming authority");
    assert_eq!(
        replay.envelope.operation_id,
        operation.envelope.operation_id
    );
    let consumed_at: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT consumed_at FROM company_extension_effect_policy_authorizations WHERE authorization_id=$1",
    )
    .bind(authorization.authorization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(consumed_at.is_some());
}

#[sqlx::test(migrations = false)]
async fn idempotent_replay_refuses_changed_policy_identity(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let effect = prepared(context);
    let input_digest = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &[],
        effect.clone(),
    )
    .await
    .unwrap();
    let changed = [advice(
        input_digest,
        "acme.salesforce",
        ExtensionPolicyAdviceDecision::Abstain,
        &[],
    )];
    let error = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &changed,
        effect,
    )
    .await
    .expect_err("idempotency must bind exact policy identity");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Conflict(_)
    ));
}

#[sqlx::test(migrations = false)]
async fn restrictive_advice_and_duplicate_advisers_fail_before_mutation(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let effect = prepared(context);
    let input_digest = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    let deny = [advice(
        input_digest.clone(),
        "acme.salesforce",
        ExtensionPolicyAdviceDecision::Deny,
        &["blocked_customer"],
    )];
    assert!(matches!(
        extension_effects::prepare_effect_operation(
            &pool,
            &pool,
            context,
            extension_row_id,
            &token,
            &deny,
            effect.clone(),
        )
        .await,
        Err(extension_effects::ExtensionEffectError::Refused(_))
    ));
    let duplicate = advice(
        input_digest,
        "acme.salesforce",
        ExtensionPolicyAdviceDecision::Abstain,
        &[],
    );
    assert!(matches!(
        extension_effects::prepare_effect_operation(
            &pool,
            &pool,
            context,
            extension_row_id,
            &token,
            &[duplicate.clone(), duplicate],
            effect,
        )
        .await,
        Err(extension_effects::ExtensionEffectError::Invalid(_))
    ));
    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1)"#,
    )
    .bind(context.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
}

#[sqlx::test(migrations = false)]
async fn terminal_task_state_is_authoritative_denial(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) =
        authority(&pool, "policy_controlled", Some(("cancelled", false))).await;
    let error = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &[],
        prepared(context),
    )
    .await
    .expect_err("terminal task must deny a new effect");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Refused(_)
    ));
}

#[sqlx::test(migrations = false)]
async fn missing_tenant_effect_policy_fails_closed(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) =
        authority_with_tenant_policy(&pool, "policy_controlled", None, false).await;
    let error = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &[],
        prepared(context),
    )
    .await
    .expect_err("missing tenant effect policy must fail closed");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Refused(_)
    ));
}

#[sqlx::test(migrations = false)]
async fn caller_cannot_forge_policy_adviser_attribution(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let effect = prepared(context);
    let input_digest = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    let forged = [advice(
        input_digest,
        "another.publisher.policy",
        ExtensionPolicyAdviceDecision::Abstain,
        &[],
    )];
    let error = extension_effects::prepare_effect_operation(
        &pool,
        &pool,
        context,
        extension_row_id,
        &token,
        &forged,
        effect,
    )
    .await
    .expect_err("caller-controlled advice must not forge another adviser identity");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Invalid(_)
    ));
}

#[sqlx::test(migrations = false)]
async fn concurrent_task_gate_change_cannot_race_past_prepare(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    let (extension_row_id, context, token) =
        authority(&pool, "policy_controlled", Some(("open", false))).await;
    let mut gate_tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
        .bind(context.company_id)
        .bind(context.task_id.unwrap())
        .execute(&mut *gate_tx)
        .await
        .unwrap();
    let prepare_pool = pool.clone();
    let mut prepare = tokio::spawn(async move {
        extension_effects::prepare_effect_operation(
            &prepare_pool,
            &prepare_pool,
            context,
            extension_row_id,
            &token,
            &[],
            prepared(context),
        )
        .await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), &mut prepare)
            .await
            .is_err(),
        "prepare crossed an uncommitted authoritative gate change"
    );
    gate_tx.commit().await.unwrap();
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), prepare)
        .await
        .unwrap()
        .unwrap()
        .expect_err("committed task gate must refuse preparation");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Refused(_)
    ));
}

/// Lightweight executable verifier used when unrelated repository binaries
/// make Cargo's integration-test target enumeration fail before this suite can
/// run. Each case exercises the same public runtime boundary against a live,
/// reviewed migration snapshot.
pub async fn run_live_case(pool: &PgPool, case: &str) {
    if std::env::var_os("HSM_SKIP_LIVE_MIGRATION").is_none() {
        migrate_reviewed_snapshot(pool).await;
    }
    if case == "all" {
        for case in [
            "terminal-task",
            "policy-persistence",
            "required-approval",
            "idempotent-policy",
            "restrictive-and-duplicate",
            "task-race",
        ] {
            run_migrated_case(pool, case).await;
        }
        return;
    }
    run_migrated_case(pool, case).await;
}

async fn run_migrated_case(pool: &PgPool, case: &str) {
    match case {
        "terminal-task" => {
            let (extension_row_id, context, token) =
                authority(pool, "policy_controlled", Some(("cancelled", false))).await;
            let error = extension_effects::prepare_effect_operation(
                pool,
                pool,
                context,
                extension_row_id,
                &token,
                &[],
                prepared(context),
            )
            .await
            .expect_err("terminal task must deny a new effect");
            assert!(matches!(
                error,
                extension_effects::ExtensionEffectError::Refused(_)
            ));
        }
        "policy-persistence" => {
            let (extension_row_id, context, token) =
                authority(pool, "policy_controlled", None).await;
            let operation = extension_effects::prepare_effect_operation(
                pool,
                pool,
                context,
                extension_row_id,
                &token,
                &[],
                prepared(context),
            )
            .await
            .unwrap();
            let stored: (String, String, String) = sqlx::query_as(
                r#"SELECT policy_input_digest,policy_advice_digest,policy_result_digest
                     FROM company_extension_effect_operations
                    WHERE company_id=$1 AND operation_id=$2"#,
            )
            .bind(context.company_id)
            .bind(operation.envelope.operation_id)
            .fetch_one(pool)
            .await
            .unwrap();
            assert!(stored.0.starts_with("sha256:"));
            assert!(stored.1.starts_with("sha256:"));
            assert!(stored.2.starts_with("sha256:"));

            let mut committed = operation.envelope.clone();
            committed.state = ExtensionEffectState::Committed;
            committed.external_reference = Some("provider:customer-1".into());
            committed.occurred_at = chrono::Utc::now();
            let transitioned = extension_effects::transition_effect_operation(
                pool,
                context,
                extension_row_id,
                &token,
                operation.state_version,
                committed,
            )
            .await
            .unwrap();
            let receipt: Value = sqlx::query_scalar(
                "SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2",
            )
            .bind(context.company_id)
            .bind(transitioned.latest_receipt_id)
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(receipt["policy_input_digest"], stored.0);
            assert_eq!(receipt["policy_advice_digest"], stored.1);
            assert_eq!(receipt["policy_result_digest"], stored.2);
        }
        "required-approval" => {
            let (extension_row_id, context, token) = authority(pool, "always", None).await;
            let effect = prepared(context);
            let operation_id = effect.operation_id;
            assert!(matches!(
                extension_effects::prepare_effect_operation(
                    pool,
                    pool,
                    context,
                    extension_row_id,
                    &token,
                    &[],
                    effect,
                )
                .await,
                Err(extension_effects::ExtensionEffectError::Refused(_))
            ));
            let counts: (i64, i64) = sqlx::query_as(
                r#"SELECT
                     (SELECT count(*) FROM company_extension_effect_operations
                       WHERE company_id=$1),
                     (SELECT count(*) FROM company_extension_effect_events
                       WHERE company_id=$1)"#,
            )
            .bind(context.company_id)
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(counts, (0, 0));
            let decision: String = sqlx::query_scalar(
                r#"SELECT payload ->> 'policy_decision'
                     FROM governance_events
                    WHERE company_id=$1
                      AND action='authored_extension_effect_policy_refused'
                      AND subject_id=$2"#,
            )
            .bind(context.company_id)
            .bind(operation_id.to_string())
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(decision, "require_human_approval");
        }
        "idempotent-policy" => {
            let (extension_row_id, context, token) =
                authority(pool, "policy_controlled", None).await;
            let effect = prepared(context);
            let input_digest = policy_input_digest(pool, context, extension_row_id, &effect).await;
            extension_effects::prepare_effect_operation(
                pool,
                pool,
                context,
                extension_row_id,
                &token,
                &[],
                effect.clone(),
            )
            .await
            .unwrap();
            let changed = [advice(
                input_digest,
                "acme.salesforce",
                ExtensionPolicyAdviceDecision::Abstain,
                &[],
            )];
            assert!(matches!(
                extension_effects::prepare_effect_operation(
                    pool,
                    pool,
                    context,
                    extension_row_id,
                    &token,
                    &changed,
                    effect,
                )
                .await,
                Err(extension_effects::ExtensionEffectError::Conflict(_))
            ));
        }
        "restrictive-and-duplicate" => {
            let (extension_row_id, context, token) =
                authority(pool, "policy_controlled", None).await;
            let effect = prepared(context);
            let input_digest = policy_input_digest(pool, context, extension_row_id, &effect).await;
            let deny = [advice(
                input_digest.clone(),
                "acme.salesforce",
                ExtensionPolicyAdviceDecision::Deny,
                &["blocked_customer"],
            )];
            assert!(matches!(
                extension_effects::prepare_effect_operation(
                    pool,
                    pool,
                    context,
                    extension_row_id,
                    &token,
                    &deny,
                    effect.clone(),
                )
                .await,
                Err(extension_effects::ExtensionEffectError::Refused(_))
            ));
            let duplicate = advice(
                input_digest,
                "acme.salesforce",
                ExtensionPolicyAdviceDecision::Abstain,
                &[],
            );
            assert!(matches!(
                extension_effects::prepare_effect_operation(
                    pool,
                    pool,
                    context,
                    extension_row_id,
                    &token,
                    &[duplicate.clone(), duplicate],
                    effect,
                )
                .await,
                Err(extension_effects::ExtensionEffectError::Invalid(_))
            ));
            let counts: (i64, i64) = sqlx::query_as(
                r#"SELECT
                     (SELECT count(*) FROM company_extension_effect_operations
                       WHERE company_id=$1),
                     (SELECT count(*) FROM company_extension_effect_events
                       WHERE company_id=$1)"#,
            )
            .bind(context.company_id)
            .fetch_one(pool)
            .await
            .unwrap();
            assert_eq!(counts, (0, 0));
        }
        "task-race" => {
            let (extension_row_id, context, token) =
                authority(pool, "policy_controlled", Some(("open", false))).await;
            let mut gate_tx = pool.begin().await.unwrap();
            sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
                .bind(context.company_id)
                .bind(context.task_id.unwrap())
                .execute(&mut *gate_tx)
                .await
                .unwrap();
            let prepare_pool = pool.clone();
            let mut prepare = tokio::spawn(async move {
                extension_effects::prepare_effect_operation(
                    &prepare_pool,
                    &prepare_pool,
                    context,
                    extension_row_id,
                    &token,
                    &[],
                    prepared(context),
                )
                .await
            });
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(500), &mut prepare)
                    .await
                    .is_err(),
                "prepare crossed an uncommitted authoritative gate change"
            );
            gate_tx.commit().await.unwrap();
            let error = tokio::time::timeout(std::time::Duration::from_secs(5), prepare)
                .await
                .unwrap()
                .unwrap()
                .expect_err("committed task gate must refuse preparation");
            assert!(matches!(
                error,
                extension_effects::ExtensionEffectError::Refused(_)
            ));
        }
        other => panic!("unknown extension policy live case: {other}"),
    }
}
