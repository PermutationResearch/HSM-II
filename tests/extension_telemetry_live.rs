use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, EffectClass, ExtensionResourceScope, ExtensionRoutingMode,
    ExtensionTelemetry, ExtensionTelemetryEventType, ExtensionTerminalStatus,
    ExtensionVerifierStatus, EXTENSION_TELEMETRY_SCHEMA,
};
use hyper_stigmergy::company_os::{extension_telemetry, extension_trust};
use sqlx::PgPool;
use uuid::Uuid;

struct Fixture {
    company_id: Uuid,
    run_id: Uuid,
    extension_row_id: Uuid,
    other_extension_row_id: Uuid,
    context: extension_trust::CapabilityTokenContext,
    token: CapabilityToken,
}

async fn migrate(pool: &PgPool) {
    let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
        .expect("HSM_COMMITTED_MIGRATIONS_DIR must name a reviewed migration snapshot");
    sqlx::migrate::Migrator::new(std::path::Path::new(&migrations))
        .await
        .unwrap()
        .run(pool)
        .await
        .unwrap();
}

fn manifest(extension_id: &str) -> serde_json::Value {
    serde_json::json!({
        "apiVersion": "hsm.extension.manifest.v1",
        "kind": "Extension",
        "metadata": {
            "id": extension_id,
            "version": "2.1.0",
            "publisher": "acme",
            "digest": format!("sha256:{}", "a".repeat(64))
        },
        "spec": {
            "type": "connector",
            "protocol": "https",
            "entrypoint": "https://connector.example.com/hsm",
            "capabilities": [{
                "id": "crm.customer.read",
                "effect": "read_only",
                "idempotencyRequired": false,
                "verificationRequired": false
            }],
            "governance": {"receipts": true}
        }
    })
}

async fn register_trusted(pool: &PgPool, company_id: Uuid, extension_id: &str) -> Uuid {
    let manifest = manifest(extension_id);
    let hash = extension_trust::canonical_manifest_hash(&manifest);
    let extension =
        extension_trust::register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .unwrap();
    extension_trust::grant_capabilities(pool, company_id, extension.id, &["crm.customer.read"])
        .await
        .unwrap();
    extension_trust::transition_extension(pool, company_id, extension.id, "reviewed", None)
        .await
        .unwrap();
    extension_trust::transition_extension(
        pool,
        company_id,
        extension.id,
        "trusted",
        Some("operator"),
    )
    .await
    .unwrap();
    extension.id
}

async fn build_fixture(pool: &PgPool) -> Fixture {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES ($1,$1) RETURNING id")
            .bind(format!("ext-telemetry-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,status) VALUES ($1,'running') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let extension_row_id = register_trusted(pool, company_id, "acme.salesforce").await;
    let other_extension_row_id = register_trusted(pool, company_id, "acme.hubspot").await;
    let context = extension_trust::CapabilityTokenContext {
        company_id,
        principal_id: Uuid::new_v4(),
        task_id: None,
        run_id: Some(run_id),
    };
    let token = extension_trust::mint_capability_token(
        pool,
        extension_row_id,
        context,
        &[CapabilityGrant {
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Invocation],
        }],
        chrono::Duration::minutes(5),
    )
    .await
    .unwrap();
    Fixture {
        company_id,
        run_id,
        extension_row_id,
        other_extension_row_id,
        context,
        token,
    }
}

fn telemetry(fixture: &Fixture, invocation_id: Uuid) -> ExtensionTelemetry {
    ExtensionTelemetry {
        schema: EXTENSION_TELEMETRY_SCHEMA.into(),
        event_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        task_id: None,
        run_id: fixture.run_id,
        invocation_id,
        extension_id: "acme.salesforce".into(),
        extension_version: "2.1.0".into(),
        sequence: 1,
        attempt: 1,
        event_type: ExtensionTelemetryEventType::InvocationStarted,
        capability: "crm.customer.read".into(),
        effect: EffectClass::ReadOnly,
        routing_mode: ExtensionRoutingMode::Tool,
        occurred_at: chrono::Utc::now(),
        latency_micros: 0,
        cost_microunits: 0,
        retry_count: 0,
        human_intervention_count: 0,
        terminal_status: ExtensionTerminalStatus::NonTerminal,
        quality_millis: None,
        verifier_status: ExtensionVerifierStatus::NotRun,
        failure_code: None,
        context_digest: format!("sha256:{}", "a".repeat(64)),
        trajectory_digest: format!("sha256:{}", "b".repeat(64)),
        correction_digest: None,
        verifier_evidence_digest: None,
    }
}

async fn record(
    pool: &PgPool,
    fixture: &Fixture,
    telemetry: ExtensionTelemetry,
) -> Result<
    extension_telemetry::ExtensionTelemetryRecord,
    extension_telemetry::ExtensionTelemetryError,
> {
    extension_telemetry::record_extension_telemetry(
        pool,
        fixture.context,
        fixture.extension_row_id,
        &fixture.token,
        telemetry,
    )
    .await
}

#[sqlx::test(migrations = false)]
async fn extension_telemetry_is_token_bound_append_only_and_secret_safe(pool: PgPool) {
    migrate(&pool).await;
    let fixture = build_fixture(&pool).await;
    let event = telemetry(&fixture, Uuid::new_v4());
    record(&pool, &fixture, event.clone()).await.unwrap();

    let stored: (String, String, i64, String, bool, Uuid, Uuid) = sqlx::query_as(
        "SELECT context_digest,trajectory_digest,cost_microunits,evidence_authority,
                promotion_eligible,token_id,principal_id
           FROM company_extension_telemetry WHERE event_id=$1",
    )
    .bind(event.event_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.0, event.context_digest);
    assert_eq!(stored.1, event.trajectory_digest);
    assert_eq!(stored.2, 0);
    assert_eq!(stored.3, "observed");
    assert!(!stored.4);
    assert_eq!(stored.5.to_string(), fixture.token.token_id);
    assert_eq!(stored.6, fixture.context.principal_id);

    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name FROM information_schema.columns
          WHERE table_schema='public' AND table_name='company_extension_telemetry'
          ORDER BY column_name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for forbidden in ["payload", "authorization", "credential", "secret"] {
        assert!(!columns.iter().any(|column| column.contains(forbidden)));
    }
    assert!(sqlx::query(
        "UPDATE company_extension_telemetry SET cost_microunits=1 WHERE event_id=$1"
    )
    .bind(event.event_id)
    .execute(&pool)
    .await
    .is_err());

    let mut foreign = event;
    foreign.company_id = Uuid::new_v4();
    assert!(record(&pool, &fixture, foreign).await.is_err());
}

#[sqlx::test(migrations = false)]
async fn extension_telemetry_refuses_wrong_row_revocation_and_kill_switch(pool: PgPool) {
    migrate(&pool).await;
    let fixture = build_fixture(&pool).await;

    assert!(extension_telemetry::record_extension_telemetry(
        &pool,
        fixture.context,
        fixture.other_extension_row_id,
        &fixture.token,
        telemetry(&fixture, Uuid::new_v4()),
    )
    .await
    .is_err());

    let token_id = Uuid::parse_str(&fixture.token.token_id).unwrap();
    extension_trust::revoke_capability_token(&pool, fixture.company_id, token_id)
        .await
        .unwrap();
    assert!(record(&pool, &fixture, telemetry(&fixture, Uuid::new_v4()))
        .await
        .is_err());

    let fixture = build_fixture(&pool).await;
    sqlx::query(
        "INSERT INTO company_extension_kill_switches(company_id,scope,run_id,reason)
         VALUES($1,'run',$2,'telemetry adversary')",
    )
    .bind(fixture.company_id)
    .bind(fixture.run_id)
    .execute(&pool)
    .await
    .unwrap();
    assert!(record(&pool, &fixture, telemetry(&fixture, Uuid::new_v4()))
        .await
        .is_err());
}

#[sqlx::test(migrations = false)]
async fn extension_telemetry_enforces_contiguous_lifecycle_and_retry_shape(pool: PgPool) {
    migrate(&pool).await;
    let fixture = build_fixture(&pool).await;
    let invocation_id = Uuid::new_v4();
    record(&pool, &fixture, telemetry(&fixture, invocation_id))
        .await
        .unwrap();

    let mut gap = telemetry(&fixture, invocation_id);
    gap.sequence = 3;
    gap.event_type = ExtensionTelemetryEventType::CapabilityRequested;
    assert!(record(&pool, &fixture, gap).await.is_err());

    let mut terminal = telemetry(&fixture, invocation_id);
    terminal.sequence = 2;
    terminal.event_type = ExtensionTelemetryEventType::InvocationFailed;
    terminal.terminal_status = ExtensionTerminalStatus::Failed;
    terminal.failure_code = Some("provider.timeout".into());
    record(&pool, &fixture, terminal).await.unwrap();

    let mut after_terminal = telemetry(&fixture, invocation_id);
    after_terminal.sequence = 3;
    after_terminal.event_type = ExtensionTelemetryEventType::CapabilityRequested;
    assert!(record(&pool, &fixture, after_terminal).await.is_err());

    let mut retry = telemetry(&fixture, invocation_id);
    retry.attempt = 2;
    retry.retry_count = 1;
    record(&pool, &fixture, retry).await.unwrap();

    let isolated_invocation = Uuid::new_v4();
    let mut skipped_attempt = telemetry(&fixture, isolated_invocation);
    skipped_attempt.attempt = 2;
    assert!(record(&pool, &fixture, skipped_attempt).await.is_err());

    let success_invocation = Uuid::new_v4();
    record(&pool, &fixture, telemetry(&fixture, success_invocation))
        .await
        .unwrap();
    let mut succeeded = telemetry(&fixture, success_invocation);
    succeeded.sequence = 2;
    succeeded.event_type = ExtensionTelemetryEventType::InvocationCompleted;
    succeeded.terminal_status = ExtensionTerminalStatus::Succeeded;
    record(&pool, &fixture, succeeded).await.unwrap();
    let mut retry_success = telemetry(&fixture, success_invocation);
    retry_success.attempt = 2;
    retry_success.retry_count = 1;
    assert!(record(&pool, &fixture, retry_success).await.is_err());
}

#[sqlx::test(migrations = false)]
async fn runtime_role_cannot_bypass_the_governed_append_path(pool: PgPool) {
    migrate(&pool).await;
    let fixture = build_fixture(&pool).await;
    let event = telemetry(&fixture, Uuid::new_v4());
    record(&pool, &fixture, event.clone()).await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(fixture.company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(sqlx::query(
        "UPDATE company_extension_telemetry SET cost_microunits=5 WHERE event_id=$1"
    )
    .bind(event.event_id)
    .execute(&mut *tx)
    .await
    .is_err());
    tx.rollback().await.unwrap();

    let has_insert: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('hsm_company_runtime','company_extension_telemetry','INSERT')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let has_function: bool = sqlx::query_scalar(
        "SELECT has_function_privilege(
            'hsm_company_runtime',
            'company_record_extension_telemetry(uuid,uuid,uuid,uuid,uuid,uuid,uuid,uuid,bigint,text,text,bigint,bigint,text,text,text,text,timestamptz,bigint,bigint,bigint,bigint,text,integer,text,text,text,text,text,text)',
            'EXECUTE')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!has_insert);
    assert!(has_function);

    extension_trust::grant_capabilities(&pool, fixture.company_id, fixture.extension_row_id, &[])
        .await
        .unwrap();
    let removed_capability = telemetry(&fixture, Uuid::new_v4());
    let token_id = Uuid::parse_str(&fixture.token.token_id).unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(fixture.company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let direct_call = sqlx::query(
        r#"SELECT company_record_extension_telemetry(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,
               $16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30
           )"#,
    )
    .bind(removed_capability.event_id)
    .bind(removed_capability.company_id)
    .bind(removed_capability.task_id)
    .bind(removed_capability.run_id)
    .bind(removed_capability.invocation_id)
    .bind(token_id)
    .bind(fixture.extension_row_id)
    .bind(fixture.context.principal_id)
    .bind(fixture.token.generation_epoch)
    .bind(&removed_capability.extension_id)
    .bind(&removed_capability.extension_version)
    .bind(1_i64)
    .bind(1_i64)
    .bind("invocation_started")
    .bind(&removed_capability.capability)
    .bind("read_only")
    .bind("tool")
    .bind(removed_capability.occurred_at)
    .bind(0_i64)
    .bind(0_i64)
    .bind(0_i64)
    .bind(0_i64)
    .bind("non_terminal")
    .bind(Option::<i32>::None)
    .bind("not_run")
    .bind(Option::<&str>::None)
    .bind(&removed_capability.context_digest)
    .bind(&removed_capability.trajectory_digest)
    .bind(Option::<&str>::None)
    .bind(Option::<&str>::None)
    .execute(&mut *tx)
    .await;
    assert!(
        direct_call.is_err(),
        "runtime function must reject a token after its current capability is removed"
    );
    tx.rollback().await.unwrap();
}
