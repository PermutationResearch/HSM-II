use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Duration;
use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, EffectClass, ExtensionEffect, ExtensionEffectState,
    ExtensionResourceScope, EXTENSION_EFFECT_SCHEMA,
};
use hsm_api_contract::extension_policy::{
    ExtensionPolicyAdvice, ExtensionPolicyAdviceDecision, ExtensionPolicyChallenge,
    EXTENSION_POLICY_ADVICE_SCHEMA,
};
use hyper_stigmergy::company_os::{
    event_signatures, extension_effects, extension_policy, extension_trust,
};
use openssl::{
    ec::{EcGroup, EcKey},
    nid::Nid,
    pkey::PKey,
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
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

/// The effect is an external write, which always needs a person's approval
/// (`core_effect_decision`). An effect that should be prepared therefore goes
/// through `prepare_approved_effect`, and a refusal test checks why the effect
/// was refused, not only that it was.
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

/// Record a person's passkey approval of exactly this challenge. The key, the
/// credential and the ceremony go through the tables and guards the product
/// uses; only the browser's part of the ceremony is filled in here.
async fn approve(
    pool: &PgPool,
    context: extension_trust::CapabilityTokenContext,
    effect: &ExtensionEffect,
    challenge: &ExtensionPolicyChallenge,
    advice_digest: &str,
) -> Uuid {
    let principal = format!("test-human-{}", Uuid::new_v4());
    let credential_id = format!("test-credential-{}", Uuid::new_v4());
    let user_unique_id = Uuid::new_v4();
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let public_key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let (signing_key_id, key_id) = event_signatures::register_webauthn_signing_key_tx(
        &mut connection,
        context.company_id,
        &principal,
        "human",
        None,
        &BASE64.encode(public_key.public_key_to_der().unwrap()),
        &principal,
        None,
        None,
    )
    .await
    .unwrap();
    drop(connection);
    sqlx::query(
        r#"INSERT INTO company_webauthn_credentials(
               company_id,signing_key_id,principal,user_unique_id,
               credential_id,passkey,counter,backup_eligible,backup_state)
           VALUES($1,$2,$3,$4,$5,$6,0,false,false)"#,
    )
    .bind(context.company_id)
    .bind(signing_key_id)
    .bind(&principal)
    .bind(user_unique_id)
    .bind(&credential_id)
    .bind(SqlxJson(json!({"cred": {
        "cred_id": credential_id,
        "counter": 0,
        "backup_eligible": false,
        "backup_state": false,
    }})))
    .execute(pool)
    .await
    .unwrap();

    // The payload a person signs, as the approval endpoint builds it.
    let payload_digest = event_signatures::payload_digest(&json!({
        "schema": "hsm.company_os.human_approval.extension_effect.v1",
        "action": "extension_effect_decided",
        "challenge_id": challenge.challenge_id,
        "operation_id": effect.operation_id,
        "principal_id": context.principal_id,
        "policy_input_digest": challenge.input_digest,
        "policy_advice_digest": advice_digest,
        "decision": "approved",
    }));
    let ceremony_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_webauthn_ceremonies(
               company_id,principal,user_unique_id,kind,payload_digest,
               challenge,state,rp_id,origin,expires_at,created_by,consumed_at)
           VALUES($1,$2,$3,'authentication',$4,$5,'{}'::jsonb,
               'localhost','http://localhost',clock_timestamp()+interval '5 minutes',
               $2,clock_timestamp())
           RETURNING id"#,
    )
    .bind(context.company_id)
    .bind(&principal)
    .bind(user_unique_id)
    .bind(&payload_digest)
    .bind(format!("test-challenge-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar(
        r#"INSERT INTO company_extension_effect_human_approvals(
               company_id,challenge_id,operation_id,effect_principal_id,
               policy_input_digest,policy_advice_digest,principal,decision,
               webauthn_key_id,webauthn_credential_id,webauthn_counter,
               webauthn_ceremony_id,webauthn_payload_digest,webauthn_response)
           VALUES($1,$2,$3,$4,$5,$6,$7,'approved',$8,$9,0,$10,$11,'{}'::jsonb)
           RETURNING approval_id"#,
    )
    .bind(context.company_id)
    .bind(challenge.challenge_id)
    .bind(effect.operation_id)
    .bind(context.principal_id)
    .bind(&challenge.input_digest)
    .bind(advice_digest)
    .bind(&principal)
    .bind(&key_id)
    .bind(&credential_id)
    .bind(ceremony_id)
    .bind(payload_digest)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Challenge, approval and authorization, in the order the product runs them.
async fn authorize_approved_effect(
    pool: &PgPool,
    context: extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    advice: &[ExtensionPolicyAdvice],
    effect: &ExtensionEffect,
) -> Uuid {
    let challenge = extension_policy::create_effect_policy_challenge(
        pool,
        context,
        extension_row_id,
        token,
        effect,
    )
    .await
    .unwrap();
    let advice_digest = extension_policy::bind_effect_policy_advice(
        pool,
        context,
        extension_row_id,
        token,
        challenge.challenge_id,
        advice,
    )
    .await
    .unwrap();
    let approval_id = approve(pool, context, effect, &challenge, &advice_digest).await;
    let authorization = extension_policy::authorize_effect_policy(
        pool,
        context,
        extension_row_id,
        token,
        challenge.challenge_id,
        advice,
        None,
    )
    .await
    .unwrap();
    assert_eq!(authorization.human_approval_id, Some(approval_id));
    authorization.authorization_id
}

async fn prepare_approved_effect(
    pool: &PgPool,
    context: extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    advice: &[ExtensionPolicyAdvice],
    effect: ExtensionEffect,
) -> Result<extension_effects::ExtensionEffectOperation, extension_effects::ExtensionEffectError> {
    let authorization_id =
        authorize_approved_effect(pool, context, extension_row_id, token, advice, &effect).await;
    extension_effects::prepare_effect_operation_with_authorization(
        pool,
        context,
        extension_row_id,
        token,
        authorization_id,
        effect,
    )
    .await
}

/// The receipt a policy refusal leaves for this operation.
async fn refusal_receipt(pool: &PgPool, company_id: Uuid, operation_id: Uuid) -> Value {
    sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
            WHERE company_id=$1
              AND action='authored_extension_effect_policy_refused'
              AND subject_id=$2"#,
    )
    .bind(company_id)
    .bind(operation_id.to_string())
    .fetch_one(pool)
    .await
    .expect("policy refusal receipt")
}

#[sqlx::test(migrations = false)]
async fn required_manifest_approval_refuses_before_effect_rows(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    required_approval_case(pool).await;
}

async fn required_approval_case(pool: PgPool) {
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
    let receipt = refusal_receipt(&pool, context.company_id, operation_id).await;
    assert_eq!(receipt["policy_decision"], "require_human_approval");
    assert_eq!(receipt["raw_effect_data_excluded"], true);
}

#[sqlx::test(migrations = false)]
async fn allowed_prepare_persists_complete_policy_identity(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    policy_persistence_case(pool).await;
}

async fn policy_persistence_case(pool: PgPool) {
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let operation = prepare_approved_effect(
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
    let authorization_id =
        authorize_approved_effect(&pool, context, extension_row_id, &token, &[], &effect).await;
    let operation = extension_effects::prepare_effect_operation_with_authorization(
        &pool,
        context,
        extension_row_id,
        &token,
        authorization_id,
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
        authorization_id,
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
    .bind(authorization_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(consumed_at.is_some());
}

#[sqlx::test(migrations = false)]
async fn idempotent_replay_refuses_changed_policy_identity(pool: PgPool) {
    migrate_reviewed_snapshot(&pool).await;
    idempotent_policy_case(pool).await;
}

async fn idempotent_policy_case(pool: PgPool) {
    let (extension_row_id, context, token) = authority(&pool, "policy_controlled", None).await;
    let effect = prepared(context);
    let input_digest = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    prepare_approved_effect(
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
    let error = prepare_approved_effect(&pool, context, extension_row_id, &token, &changed, effect)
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
    restrictive_and_duplicate_case(pool).await;
}

async fn restrictive_and_duplicate_case(pool: PgPool) {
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
    let receipt = refusal_receipt(&pool, context.company_id, effect.operation_id).await;
    assert_eq!(receipt["policy_decision"], "deny", "{receipt}");
    assert_eq!(receipt["policy_reason_codes"], json!(["blocked_customer"]));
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
    terminal_task_case(pool).await;
}

async fn terminal_task_case(pool: PgPool) {
    let (extension_row_id, context, token) =
        authority(&pool, "policy_controlled", Some(("cancelled", false))).await;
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
    .expect_err("terminal task must deny a new effect");
    assert!(matches!(
        error,
        extension_effects::ExtensionEffectError::Refused(_)
    ));
    let receipt = refusal_receipt(&pool, context.company_id, operation_id).await;
    assert_eq!(receipt["policy_decision"], "deny", "{receipt}");
    assert!(
        receipt["policy_contributors"]
            .as_array()
            .is_some_and(|contributors| contributors.contains(&json!("task"))),
        "the task state must be what refused the effect: {receipt}"
    );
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
    assert!(
        matches!(
            &error,
            extension_effects::ExtensionEffectError::Refused(reason)
                if reason.contains("policy is not provisioned")
        ),
        "{error:?}"
    );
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
    task_race_case(pool).await;
}

async fn task_race_case(pool: PgPool) {
    let (extension_row_id, context, token) =
        authority(&pool, "policy_controlled", Some(("open", false))).await;
    let effect = prepared(context);
    let ungated = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    let mut gate_tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
        .bind(context.company_id)
        .bind(context.task_id.unwrap())
        .execute(&mut *gate_tx)
        .await
        .unwrap();
    let prepare_pool = pool.clone();
    let prepare_effect = effect.clone();
    let mut prepare = tokio::spawn(async move {
        extension_effects::prepare_effect_operation(
            &prepare_pool,
            &prepare_pool,
            context,
            extension_row_id,
            &token,
            &[],
            prepare_effect,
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
    // The refusal was decided on the gate as committed, not as first read.
    let gated = policy_input_digest(&pool, context, extension_row_id, &effect).await;
    assert_ne!(gated, ungated);
    let receipt = refusal_receipt(&pool, context.company_id, effect.operation_id).await;
    assert_eq!(receipt["policy_input_digest"], gated);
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
    let pool = pool.clone();
    match case {
        "terminal-task" => terminal_task_case(pool).await,
        "policy-persistence" => policy_persistence_case(pool).await,
        "required-approval" => required_approval_case(pool).await,
        "idempotent-policy" => idempotent_policy_case(pool).await,
        "restrictive-and-duplicate" => restrictive_and_duplicate_case(pool).await,
        "task-race" => task_race_case(pool).await,
        other => panic!("unknown extension policy live case: {other}"),
    }
}
