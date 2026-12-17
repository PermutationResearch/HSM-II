use chrono::{Duration, TimeZone, Utc};
use company_os_core::decision_episode::{
    DecisionAlternative, DecisionCommand, DecisionEvent, DecisionMode, DecisionResolution,
    ExpectedOutcome, OpenDecision, OutcomeDirection, Recommendation, RecommendationModelProvenance,
};
use company_os_core::decision_episode_store::{
    DecisionEpisodeRepository, DecisionEpisodeStoreError, DecisionExecutionSourceKind,
    DecisionSettlementDisposition, InMemoryDecisionEpisodeRepository,
    PostgresDecisionEpisodeRepository,
};
use serde_json::json;
use uuid::Uuid;

const STORAGE_MIGRATION: &str =
    include_str!("../../../migrations/20260912010000__company_decision_episodes.sql");
const ACTION_BINDING_MIGRATION: &str =
    include_str!("../../../migrations/20260914010000__company_decision_action_bindings.sql");

fn open_decision(company_id: Uuid, episode_id: Uuid) -> OpenDecision {
    let opened_at = Utc.with_ymd_and_hms(2026, 9, 13, 12, 0, 0).unwrap();
    OpenDecision {
        episode_id,
        company_id,
        task_id: None,
        goal_id: None,
        dri_ref: "role:engineering-lead".into(),
        opened_by: "user:operator".into(),
        question: "Where should the next engineering week go?".into(),
        objective: "Allocate scarce capacity to the highest-value constraint.".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: "blocked_customer_hours".into(),
            direction: OutcomeDirection::Decrease,
            target: None,
            evaluation_note: "Compare at the declared horizon.".into(),
        }],
        alternatives: vec![
            DecisionAlternative {
                key: "reliability".into(),
                label: "Reliability work".into(),
            },
            DecisionAlternative {
                key: "onboarding".into(),
                label: "Onboarding work".into(),
            },
        ],
        context_digest: format!("sha256:{}", "a".repeat(64)),
        policy_version: "capacity-allocation.v1".into(),
        policy_digest: format!("sha256:{}", "b".repeat(64)),
        outcome_horizon_at: opened_at + Duration::days(14),
        opened_at,
    }
}

fn recommendation(at: chrono::DateTime<Utc>) -> DecisionCommand {
    DecisionCommand::RecordRecommendation(Recommendation {
        option_key: "reliability".into(),
        rationale: "It removes the largest measured constraint.".into(),
        confidence: 0.78,
        evidence_refs: vec!["metric:blocked-hours/2026-w37".into()],
        recommended_at: at,
        model_provenance: None,
    })
}

#[tokio::test]
async fn in_memory_repository_is_idempotent_and_replays_appended_commands() {
    let repository = InMemoryDecisionEpisodeRepository::default();
    let company_id = Uuid::new_v4();
    let episode_id = Uuid::new_v4();
    let open = open_decision(company_id, episode_id);

    let created = repository
        .create("capacity:2026-w38", open.clone())
        .await
        .unwrap();
    let retried = repository
        .create("capacity:2026-w38", open.clone())
        .await
        .unwrap();
    assert_eq!(created.document, retried.document);
    assert_eq!(created.head.sequence, 0);

    let recommended = repository
        .append(company_id, episode_id, recommendation(open.opened_at))
        .await
        .unwrap();
    assert_eq!(recommended.head.sequence, 1);
    assert_eq!(
        recommended.snapshot.recommended_option_key.as_deref(),
        Some("reliability")
    );
    assert!(!recommended.snapshot.has_execution_authority);

    let resolved = repository
        .append(
            company_id,
            episode_id,
            DecisionCommand::Resolve(DecisionResolution {
                option_key: "reliability".into(),
                mode: DecisionMode::Automated,
                decided_by: "policy:capacity-allocation.v1".into(),
                authority_ref: "approval:approved-42".into(),
                decided_at: open.opened_at + Duration::minutes(2),
            }),
        )
        .await
        .unwrap();
    assert_eq!(resolved.head.sequence, 2);

    let loaded = repository.load(company_id, episode_id).await.unwrap();
    assert_eq!(loaded.document.events.len(), 2);
    assert_eq!(loaded.snapshot, resolved.snapshot);
    assert_eq!(loaded.head.event_hash, resolved.head.event_hash);
}

#[tokio::test]
async fn decision_keys_and_episode_ids_are_company_scoped_without_cross_tenant_reads() {
    let repository = InMemoryDecisionEpisodeRepository::default();
    let company_a = Uuid::new_v4();
    let company_b = Uuid::new_v4();
    let shared_episode_id = Uuid::new_v4();

    repository
        .create(
            "weekly-capacity",
            open_decision(company_a, shared_episode_id),
        )
        .await
        .unwrap();
    repository
        .create(
            "weekly-capacity",
            open_decision(company_b, shared_episode_id),
        )
        .await
        .unwrap();

    assert!(repository.load(company_a, shared_episode_id).await.is_ok());
    assert!(repository.load(company_b, shared_episode_id).await.is_ok());
    assert_eq!(repository.list(company_a).await.unwrap().len(), 1);
    assert_eq!(repository.list(company_b).await.unwrap().len(), 1);

    let missing = repository.load(Uuid::new_v4(), shared_episode_id).await;
    assert!(matches!(missing, Err(DecisionEpisodeStoreError::NotFound)));
}

#[tokio::test]
async fn a_reused_decision_key_with_different_open_evidence_is_a_conflict() {
    let repository = InMemoryDecisionEpisodeRepository::default();
    let company_id = Uuid::new_v4();
    let first = open_decision(company_id, Uuid::new_v4());
    let mut changed = open_decision(company_id, Uuid::new_v4());
    changed.objective = "A materially different objective".into();

    repository.create("same-key", first).await.unwrap();
    let result = repository.create("same-key", changed).await;

    assert!(matches!(
        result,
        Err(DecisionEpisodeStoreError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn invalid_commands_do_not_append_partial_events() {
    let repository = InMemoryDecisionEpisodeRepository::default();
    let company_id = Uuid::new_v4();
    let episode_id = Uuid::new_v4();
    let open = open_decision(company_id, episode_id);
    repository.create("capacity", open.clone()).await.unwrap();

    let result = repository
        .append(
            company_id,
            episode_id,
            DecisionCommand::Resolve(DecisionResolution {
                option_key: "onboarding".into(),
                mode: DecisionMode::Automated,
                decided_by: "agent:allocator".into(),
                authority_ref: "approval:42".into(),
                decided_at: open.opened_at,
            }),
        )
        .await;

    assert!(matches!(result, Err(DecisionEpisodeStoreError::Domain(_))));
    assert!(repository
        .load(company_id, episode_id)
        .await
        .unwrap()
        .document
        .events
        .is_empty());
}

async fn install_episode_schema(pool: &sqlx::PgPool) -> Uuid {
    sqlx::raw_sql(
        r#"
        CREATE TABLE public.companies (
            id UUID PRIMARY KEY,
            slug TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL
        );
        CREATE TABLE public.goals (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL REFERENCES public.companies(id),
            title TEXT NOT NULL
        );
        CREATE TABLE public.tasks (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL REFERENCES public.companies(id),
            title TEXT NOT NULL
        );
        CREATE FUNCTION public.app_current_company_id() RETURNS UUID
        LANGUAGE sql STABLE AS $$
            SELECT nullif(current_setting('app.current_company_id', true), '')::uuid
        $$;
        "#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::raw_sql(STORAGE_MIGRATION)
        .execute(pool)
        .await
        .unwrap();

    let company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO public.companies(id, slug, display_name) VALUES ($1,$2,$3)")
        .bind(company_id)
        .bind(format!("company-{company_id}"))
        .bind("Decision test")
        .execute(pool)
        .await
        .unwrap();
    company_id
}

#[sqlx::test]
async fn conditional_append_rejects_a_stale_sequence_or_hash(pool: sqlx::PgPool) {
    let company_id = install_episode_schema(&pool).await;
    let repository = PostgresDecisionEpisodeRepository::new(pool.clone());
    let episode_id = Uuid::new_v4();
    let open = open_decision(company_id, episode_id);
    let created = repository
        .create("head-checked", open.clone())
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let appended = PostgresDecisionEpisodeRepository::append_if_head_tx(
        &mut tx,
        company_id,
        episode_id,
        recommendation(open.opened_at),
        &created.head,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut wrong_hash = appended.head.clone();
    wrong_hash.event_hash = None;
    for expected in [&created.head, &wrong_hash] {
        let mut tx = pool.begin().await.unwrap();
        let result = PostgresDecisionEpisodeRepository::append_if_head_tx(
            &mut tx,
            company_id,
            episode_id,
            recommendation(open.opened_at),
            expected,
        )
        .await;
        assert!(matches!(
            result,
            Err(DecisionEpisodeStoreError::HeadConflict)
        ));
        tx.commit().await.unwrap();
    }
    let loaded = repository.load(company_id, episode_id).await.unwrap();
    assert_eq!(loaded.head, appended.head);
    assert_eq!(loaded.document.events.len(), 1);
}

#[sqlx::test]
async fn codex_provenance_is_preserved_when_reloading_the_episode(pool: sqlx::PgPool) {
    let company_id = install_episode_schema(&pool).await;
    let repository = PostgresDecisionEpisodeRepository::new(pool.clone());
    let episode_id = Uuid::new_v4();
    let open = open_decision(company_id, episode_id);
    let created = repository
        .create("codex-provenance", open.clone())
        .await
        .unwrap();
    let provenance = RecommendationModelProvenance {
        provider: "codex".into(),
        requested_model: "codex-model-alias".into(),
        reported_model: None,
        checkpoint: None,
        provider_thread_id: "fixture-thread".into(),
        inference_receipt_id: Uuid::from_u128(31),
        input_digest: format!("sha256:{}", "a".repeat(64)),
        output_digest: format!("sha256:{}", "b".repeat(64)),
    };
    let DecisionCommand::RecordRecommendation(mut recommendation) = recommendation(open.opened_at)
    else {
        panic!("expected a recommendation command")
    };
    recommendation.model_provenance = Some(provenance.clone());

    let mut tx = pool.begin().await.unwrap();
    let appended = PostgresDecisionEpisodeRepository::append_if_head_tx(
        &mut tx,
        company_id,
        episode_id,
        DecisionCommand::RecordRecommendation(recommendation),
        &created.head,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let reloaded = repository.load(company_id, episode_id).await.unwrap();
    assert_eq!(reloaded.head, appended.head);
    let [DecisionEvent::RecommendationRecorded(recommendation)] =
        reloaded.document.events.as_slice()
    else {
        panic!("expected exactly one persisted recommendation")
    };
    assert_eq!(recommendation.model_provenance.as_ref(), Some(&provenance));
}

#[sqlx::test]
async fn postgres_repository_persists_the_same_public_contract(pool: sqlx::PgPool) {
    let company_id = install_episode_schema(&pool).await;
    sqlx::raw_sql(
        r#"
        CREATE TABLE public.company_command_execution_receipts (
            execution_id UUID PRIMARY KEY,
            company_id UUID,
            status TEXT NOT NULL,
            receipt JSONB NOT NULL,
            recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
        );
        CREATE TABLE public.company_tool_execution_events (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            execution_id UUID NOT NULL,
            aggregate_version BIGINT NOT NULL,
            event_type TEXT NOT NULL,
            from_snapshot JSONB,
            snapshot JSONB,
            created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
            UNIQUE(company_id, execution_id, aggregate_version)
        );
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(ACTION_BINDING_MIGRATION)
        .execute(&pool)
        .await
        .unwrap();

    let repository =
        company_os_core::decision_episode_store::PostgresDecisionEpisodeRepository::new(
            pool.clone(),
        );

    // Production connects as a NOINHERIT login and assumes a least-privilege
    // runtime role. That role may append evidence but may not update immutable
    // Decision Episode roots.
    let restricted_role = format!("decision_episode_runtime_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {restricted_role} NOLOGIN"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(&format!(
        "GRANT USAGE ON SCHEMA public TO {restricted_role}; \
         GRANT SELECT, INSERT ON public.company_decision_episodes, \
             public.company_decision_episode_events, \
             public.company_decision_outcome_requests TO {restricted_role}"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let restricted_episode_id = Uuid::new_v4();
    let restricted_open = open_decision(company_id, restricted_episode_id);
    let mut restricted_tx = pool.begin().await.unwrap();
    PostgresDecisionEpisodeRepository::create_tx(
        &mut restricted_tx,
        "capacity:least-privilege-runtime",
        restricted_open.clone(),
    )
    .await
    .unwrap();
    sqlx::query(&format!("SET LOCAL ROLE {restricted_role}"))
        .execute(&mut *restricted_tx)
        .await
        .unwrap();
    let restricted_append = PostgresDecisionEpisodeRepository::append_tx(
        &mut restricted_tx,
        company_id,
        restricted_episode_id,
        recommendation(restricted_open.opened_at),
    )
    .await;
    restricted_tx.rollback().await.unwrap();
    sqlx::query(&format!("DROP OWNED BY {restricted_role}"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(&format!("DROP ROLE {restricted_role}"))
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        restricted_append.is_ok(),
        "the least-privilege runtime role must append without UPDATE authority: {restricted_append:?}"
    );

    let episode_id = Uuid::new_v4();
    let mut open = open_decision(company_id, episode_id);
    // A Linux clock can supply a fraction that rounds into the next microsecond.
    open.opened_at += Duration::nanoseconds(999);
    open.outcome_horizon_at += Duration::nanoseconds(999);
    repository
        .create("capacity:2026-w38", open.clone())
        .await
        .unwrap();

    repository
        .append(company_id, episode_id, recommendation(open.opened_at))
        .await
        .unwrap();

    let left = repository.clone();
    let right = repository.clone();
    let (left_result, right_result) = tokio::join!(
        left.append(company_id, episode_id, recommendation(open.opened_at)),
        right.append(company_id, episode_id, recommendation(open.opened_at)),
    );
    left_result.unwrap();
    right_result.unwrap();

    let loaded = repository.load(company_id, episode_id).await.unwrap();
    assert_eq!(loaded.head.sequence, 3);
    assert_eq!(loaded.document.open, open, "preserve the signed timestamps");
    assert_eq!(loaded.document.events.len(), 3);
    assert_eq!(repository.list(company_id).await.unwrap().len(), 1);

    let mut premature_tx = pool.begin().await.unwrap();
    let premature = PostgresDecisionEpisodeRepository::materialize_due_outcome_requests_tx(
        &mut premature_tx,
        company_id,
        open.outcome_horizon_at,
        "user:operator",
        100,
    )
    .await
    .unwrap();
    premature_tx.commit().await.unwrap();
    assert!(
        premature.is_empty(),
        "an outcome request requires an attributable resolution"
    );

    repository
        .append(
            company_id,
            episode_id,
            DecisionCommand::Resolve(DecisionResolution {
                option_key: "reliability".into(),
                mode: DecisionMode::Automated,
                decided_by: "policy:capacity-allocation.v1".into(),
                authority_ref: "policy-grant:capacity-allocation.v1".into(),
                decided_at: open.opened_at + Duration::minutes(2),
            }),
        )
        .await
        .unwrap();

    let command_execution_id = Uuid::new_v4();
    let command_receipt = json!({
        "schema": "hsm.company_os.command_execution_receipt.v1",
        "execution_id": command_execution_id,
        "status": "succeeded"
    });
    sqlx::query(
        "INSERT INTO company_command_execution_receipts \
         (execution_id,company_id,status,receipt) VALUES($1,$2,'succeeded',$3)",
    )
    .bind(command_execution_id)
    .bind(company_id)
    .bind(sqlx::types::Json(command_receipt))
    .execute(&pool)
    .await
    .unwrap();
    let mut command_tx = pool.begin().await.unwrap();
    let command_binding = PostgresDecisionEpisodeRepository::bind_execution_tx(
        &mut command_tx,
        company_id,
        episode_id,
        DecisionExecutionSourceKind::CommandExecution,
        command_execution_id,
        "user:operator",
    )
    .await
    .unwrap();
    let no_settlement = PostgresDecisionEpisodeRepository::bind_settlement_tx(
        &mut command_tx,
        company_id,
        episode_id,
        command_binding.binding_id,
        "user:operator",
    )
    .await;
    assert!(matches!(
        no_settlement,
        Err(DecisionEpisodeStoreError::SettlementEvidenceUnavailable)
    ));
    command_tx.commit().await.unwrap();

    let tool_execution_id = Uuid::new_v4();
    let baseline_event_id = Uuid::new_v4();
    let baseline = json!({
        "id": tool_execution_id,
        "company_id": company_id,
        "status": "running",
        "flow": {"governed_effect": {"state": "prepared"}}
    });
    sqlx::query(
        "INSERT INTO company_tool_execution_events \
         (id,company_id,execution_id,aggregate_version,event_type,from_snapshot,snapshot) \
         VALUES($1,$2,$3,1,'tool_execution_baseline.v1',NULL,$4)",
    )
    .bind(baseline_event_id)
    .bind(company_id)
    .bind(tool_execution_id)
    .bind(sqlx::types::Json(baseline.clone()))
    .execute(&pool)
    .await
    .unwrap();
    let mut tool_tx = pool.begin().await.unwrap();
    let tool_binding = PostgresDecisionEpisodeRepository::bind_execution_tx(
        &mut tool_tx,
        company_id,
        episode_id,
        DecisionExecutionSourceKind::ToolExecution,
        tool_execution_id,
        "user:operator",
    )
    .await
    .unwrap();
    tool_tx.commit().await.unwrap();

    let settled_event_id = Uuid::new_v4();
    let settled = json!({
        "id": tool_execution_id,
        "company_id": company_id,
        "status": "success",
        "flow": {"governed_effect": {"state": "committed"}}
    });
    sqlx::query(
        "INSERT INTO company_tool_execution_events \
         (id,company_id,execution_id,aggregate_version,event_type,from_snapshot,snapshot) \
         VALUES($1,$2,$3,2,'tool_execution_changed.v1',$4,$5)",
    )
    .bind(settled_event_id)
    .bind(company_id)
    .bind(tool_execution_id)
    .bind(sqlx::types::Json(baseline))
    .bind(sqlx::types::Json(settled))
    .execute(&pool)
    .await
    .unwrap();
    let mut settlement_tx = pool.begin().await.unwrap();
    let settlement = PostgresDecisionEpisodeRepository::bind_settlement_tx(
        &mut settlement_tx,
        company_id,
        episode_id,
        tool_binding.binding_id,
        "user:operator",
    )
    .await
    .unwrap();
    assert_eq!(
        settlement.disposition,
        DecisionSettlementDisposition::Committed
    );
    let (executions, settlements) = PostgresDecisionEpisodeRepository::load_action_bindings_tx(
        &mut settlement_tx,
        company_id,
        episode_id,
    )
    .await
    .unwrap();
    settlement_tx.commit().await.unwrap();
    assert_eq!(executions.len(), 2);
    assert_eq!(settlements, vec![settlement]);

    let mut outcome_tx = pool.begin().await.unwrap();
    let materialized = PostgresDecisionEpisodeRepository::materialize_due_outcome_requests_tx(
        &mut outcome_tx,
        company_id,
        open.outcome_horizon_at,
        "user:operator",
        100,
    )
    .await
    .unwrap();
    outcome_tx.commit().await.unwrap();
    assert_eq!(materialized.len(), 1);
    assert_eq!(materialized[0].episode_id, episode_id);
    assert!(materialized[0].latest_outcome.is_none());

    let mut replay_tx = pool.begin().await.unwrap();
    let replayed = PostgresDecisionEpisodeRepository::materialize_due_outcome_requests_tx(
        &mut replay_tx,
        company_id,
        open.outcome_horizon_at + Duration::days(1),
        "user:operator",
        100,
    )
    .await
    .unwrap();
    let requests = PostgresDecisionEpisodeRepository::list_outcome_requests_tx(
        &mut replay_tx,
        company_id,
        100,
    )
    .await
    .unwrap();
    replay_tx.commit().await.unwrap();
    assert!(replayed.is_empty(), "materialization must be idempotent");
    assert_eq!(requests, materialized);

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company_id.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    let mutation = sqlx::query(
        "UPDATE public.company_decision_episode_events SET event_kind='decision_resolved' \
         WHERE company_id=$1 AND episode_id=$2 AND sequence=1",
    )
    .bind(company_id)
    .bind(episode_id)
    .execute(&mut *tx)
    .await;
    assert!(mutation.is_err(), "event updates must fail closed");
}
