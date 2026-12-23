use chrono::{Duration, Utc};
use company_os_core::decision_episode::{
    DecisionAlternative, DecisionCommand, DecisionMode, DecisionResolution, ExpectedOutcome,
    LearningProposal, OpenDecision, OutcomeComparison, OutcomeDirection, OutcomeMeasure,
    OutcomeObservation, OutcomeStatus, OutcomeValue, ProvenanceClass, Recommendation,
};
use company_os_core::decision_episode_store::{
    DecisionEpisodeRepository, PostgresDecisionEpisodeRepository,
};
use company_os_core::decision_learning_consumer::PostgresDecisionLearningConsumer;
use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisodeRoot, ProtectedEvaluator,
};
use company_os_core::improvement_episode_store::{
    ImprovementEpisodeStoreError, PostgresImprovementEpisodeRepository,
};
use serde_json::json;
use uuid::Uuid;

const DECISION_MIGRATION: &str =
    include_str!("../../../migrations/20260912010000__company_decision_episodes.sql");
const IMPROVEMENT_MIGRATION: &str =
    include_str!("../../../migrations/20260914020000__company_improvement_episodes.sql");
const LEARNING_CONSUMER_MIGRATION: &str =
    include_str!("../../../migrations/20260914030000__company_decision_learning_influences.sql");

#[sqlx::test]
async fn improvement_episode_binds_only_canonical_successor_evidence(pool: sqlx::PgPool) {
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
        CREATE TABLE public.company_skills (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.self_improvement_proposals (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.si_eval_runs (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            proposal_id UUID NOT NULL,
            pack_id UUID,
            stage TEXT NOT NULL,
            result JSONB NOT NULL,
            passed BOOLEAN NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.trace_skill_promotions (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            self_improvement_proposal_id UUID,
            status TEXT NOT NULL,
            verifier TEXT,
            verified_at TIMESTAMPTZ,
            promoted_skill_id UUID,
            skill_content_digest TEXT,
            evidence_trace_ids UUID[] NOT NULL DEFAULT ARRAY[]::UUID[],
            evidence_task_ids UUID[] NOT NULL DEFAULT ARRAY[]::UUID[],
            regression_eval_run_id UUID,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.agent_runs_stored (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.self_improvement_applies (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            proposal_id UUID NOT NULL,
            UNIQUE(company_id, id)
        );
        CREATE TABLE public.company_observed_si_cycles (
            id UUID PRIMARY KEY,
            company_id UUID NOT NULL,
            proposal_id UUID NOT NULL,
            eval_run_id UUID NOT NULL,
            promotion_id UUID NOT NULL,
            promoted_skill_id UUID NOT NULL,
            exposure_run_id UUID NOT NULL,
            exposure_trace_id UUID NOT NULL,
            outcome_apply_id UUID NOT NULL,
            evidence_digest TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
        );
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(DECISION_MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(IMPROVEMENT_MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(LEARNING_CONSUMER_MIGRATION)
        .execute(&pool)
        .await
        .unwrap();

    let company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Improvement test')")
        .bind(company_id)
        .bind(format!("improvement-{company_id}"))
        .execute(&pool)
        .await
        .unwrap();

    let decision_episode_id = Uuid::new_v4();
    let outcome_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    let opened_at = Utc::now() - Duration::hours(3);
    let outcome_horizon = opened_at + Duration::hours(1);
    let decision_repository = PostgresDecisionEpisodeRepository::new(pool.clone());
    let open = OpenDecision {
        episode_id: decision_episode_id,
        company_id,
        task_id: None,
        goal_id: None,
        dri_ref: "person:operations-dri".into(),
        opened_by: "person:operations-dri".into(),
        question: "Which capacity policy should govern the next allocation?".into(),
        objective: "Improve evidenced allocation outcomes.".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: "allocation_quality".into(),
            direction: OutcomeDirection::Increase,
            target: None,
            evaluation_note: "Compare with the frozen policy baseline.".into(),
        }],
        alternatives: vec![
            DecisionAlternative {
                key: "current".into(),
                label: "Keep current policy".into(),
            },
            DecisionAlternative {
                key: "reliability".into(),
                label: "Prefer reliability".into(),
            },
        ],
        context_digest: format!("sha256:{}", "a".repeat(64)),
        policy_version: "capacity.v1".into(),
        policy_digest: format!("sha256:{}", "b".repeat(64)),
        outcome_horizon_at: outcome_horizon,
        opened_at,
    };
    decision_repository
        .create("capacity:learning-source", open)
        .await
        .unwrap();
    decision_repository
        .append(
            company_id,
            decision_episode_id,
            DecisionCommand::RecordRecommendation(Recommendation {
                option_key: "reliability".into(),
                rationale: "The evidence favors the reliability policy.".into(),
                confidence: 0.8,
                evidence_refs: vec!["eval:capacity:v1".into()],
                recommended_at: opened_at + Duration::minutes(1),
                model_provenance: None,
            }),
        )
        .await
        .unwrap();
    decision_repository
        .append(
            company_id,
            decision_episode_id,
            DecisionCommand::Resolve(DecisionResolution {
                option_key: "reliability".into(),
                mode: DecisionMode::Automated,
                decided_by: "policy:capacity.v1".into(),
                authority_ref: "grant:capacity-low-risk".into(),
                decided_at: opened_at + Duration::minutes(2),
            }),
        )
        .await
        .unwrap();
    decision_repository
        .append(
            company_id,
            decision_episode_id,
            DecisionCommand::ObserveOutcome(OutcomeObservation {
                observation_id: outcome_id,
                status: OutcomeStatus::Mature,
                summary: "Allocation quality improved, with a recurring exception.".into(),
                measures: vec![OutcomeMeasure {
                    metric: "allocation_quality".into(),
                    value: OutcomeValue::Known {
                        canonical_value: "0.84".into(),
                        unit: "ratio".into(),
                        currency: None,
                        provenance: ProvenanceClass::Observed,
                    },
                }],
                comparison: OutcomeComparison::Baseline {
                    baseline_ref: "capacity.v1".into(),
                },
                evidence_refs: vec!["warehouse:allocation:week-38".into()],
                observed_at: outcome_horizon,
                as_of: outcome_horizon,
            }),
        )
        .await
        .unwrap();
    let proposed_at = outcome_horizon + Duration::minutes(1);
    decision_repository
        .append(
            company_id,
            decision_episode_id,
            DecisionCommand::ProposeLearning(LearningProposal {
                proposal_id,
                target_policy_ref: "policy:capacity.v2".into(),
                hypothesis: "Explicit renewal-risk context will reduce allocation exceptions."
                    .into(),
                change_summary: "Add renewal-risk context to capacity allocation.".into(),
                evidence_refs: vec!["warehouse:allocation:week-38".into()],
                proposed_at,
            }),
        )
        .await
        .unwrap();
    sqlx::query("INSERT INTO self_improvement_proposals(id,company_id) VALUES($1,$2)")
        .bind(proposal_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

    let improvement_id = Uuid::new_v4();
    let root = ImprovementEpisodeRoot {
        episode_id: improvement_id,
        company_id,
        source_decision_episode_id: decision_episode_id,
        source_outcome_observation_id: outcome_id,
        learning_proposal_id: proposal_id,
        evaluator: ProtectedEvaluator {
            evaluator_ref: "eval-pack:capacity".into(),
            evaluator_version: "2".into(),
            evaluator_digest: format!("sha256:{}", "c".repeat(64)),
        },
        budget: ImprovementBudget {
            max_trials: 10,
            max_spend_microunits: 1_000_000,
        },
        opened_by: "person:operations-dri".into(),
        opened_at: proposed_at + Duration::minutes(1),
    };
    let mut create_tx = pool.begin().await.unwrap();
    let created = PostgresImprovementEpisodeRepository::create_tx(
        &mut create_tx,
        "capacity:exception-learning",
        root,
    )
    .await
    .unwrap();
    create_tx.commit().await.unwrap();
    assert_eq!(created.source_outcome_sequence, 3);
    assert_eq!(created.source_learning_sequence, 4);
    assert!(created.evaluations.is_empty());
    assert!(created.promotions.is_empty());
    assert!(created.successor.is_none());
    let mut unqualified_tx = pool.begin().await.unwrap();
    let unqualified =
        PostgresDecisionLearningConsumer::list_qualified_tx(&mut unqualified_tx, company_id)
            .await
            .unwrap();
    unqualified_tx.commit().await.unwrap();
    assert!(
        unqualified.is_empty(),
        "an unevaluated Improvement Episode must not enter decision context"
    );

    let eval_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO si_eval_runs(id,company_id,proposal_id,stage,result,passed) \
         VALUES($1,$2,$3,'candidate_effect',$4,true)",
    )
    .bind(eval_id)
    .bind(company_id)
    .bind(proposal_id)
    .bind(json!({"candidate_mean":0.91,"baseline_mean":0.84}))
    .execute(&pool)
    .await
    .unwrap();
    let mut eval_tx = pool.begin().await.unwrap();
    let evaluation = PostgresImprovementEpisodeRepository::bind_evaluation_tx(
        &mut eval_tx,
        company_id,
        improvement_id,
        eval_id,
        "person:independent-verifier",
    )
    .await
    .unwrap();
    eval_tx.commit().await.unwrap();
    assert_eq!(evaluation.source_document["passed"], true);

    let skill_id = Uuid::new_v4();
    let promotion_id = Uuid::new_v4();
    sqlx::query("INSERT INTO company_skills(id,company_id) VALUES($1,$2)")
        .bind(skill_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO trace_skill_promotions
           (id,company_id,self_improvement_proposal_id,status,verifier,verified_at,
            promoted_skill_id,skill_content_digest,regression_eval_run_id)
           VALUES($1,$2,$3,'promoted','person:independent-verifier',clock_timestamp(),
                  $4,$5,$6)"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(proposal_id)
    .bind(skill_id)
    .bind("d".repeat(64))
    .bind(eval_id)
    .execute(&pool)
    .await
    .unwrap();
    let mut promotion_tx = pool.begin().await.unwrap();
    let promotion = PostgresImprovementEpisodeRepository::bind_promotion_tx(
        &mut promotion_tx,
        company_id,
        improvement_id,
        promotion_id,
        "person:operations-dri",
    )
    .await
    .unwrap();
    promotion_tx.commit().await.unwrap();
    assert_eq!(promotion.promoted_skill_id, skill_id);

    let exposure_run_id = Uuid::new_v4();
    let apply_id = Uuid::new_v4();
    let cycle_id = Uuid::new_v4();
    sqlx::query("INSERT INTO agent_runs_stored(id,company_id) VALUES($1,$2)")
        .bind(exposure_run_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO self_improvement_applies(id,company_id,proposal_id) VALUES($1,$2,$3)")
        .bind(apply_id)
        .bind(company_id)
        .bind(proposal_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO company_observed_si_cycles
           (id,company_id,proposal_id,eval_run_id,promotion_id,promoted_skill_id,
            exposure_run_id,exposure_trace_id,outcome_apply_id,evidence_digest)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(cycle_id)
    .bind(company_id)
    .bind(proposal_id)
    .bind(eval_id)
    .bind(promotion_id)
    .bind(skill_id)
    .bind(exposure_run_id)
    .bind(Uuid::new_v4())
    .bind(apply_id)
    .bind("e".repeat(64))
    .execute(&pool)
    .await
    .unwrap();
    let mut successor_tx = pool.begin().await.unwrap();
    let successor = PostgresImprovementEpisodeRepository::bind_successor_tx(
        &mut successor_tx,
        company_id,
        improvement_id,
        cycle_id,
        "person:operations-dri",
    )
    .await
    .unwrap();
    successor_tx.commit().await.unwrap();
    assert_eq!(successor.exposure_run_id, exposure_run_id);

    let mut qualified_tx = pool.begin().await.unwrap();
    let qualified =
        PostgresDecisionLearningConsumer::list_qualified_tx(&mut qualified_tx, company_id)
            .await
            .unwrap();
    qualified_tx.commit().await.unwrap();
    assert_eq!(qualified.len(), 1);
    assert_eq!(qualified[0].improvement_episode_id, improvement_id);
    assert_eq!(qualified[0].target_policy_ref, "policy:capacity.v2");
    assert_eq!(qualified[0].source_cycle_id, cycle_id);
    assert_eq!(qualified[0].promoted_skill_id, skill_id);

    let consumer_episode_id = Uuid::new_v4();
    let consumer_opened_at = Utc::now();
    decision_repository
        .create(
            "capacity:learning-consumer",
            OpenDecision {
                episode_id: consumer_episode_id,
                company_id,
                task_id: None,
                goal_id: None,
                dri_ref: "person:operations-dri".into(),
                opened_by: "person:operations-dri".into(),
                question: "Which policy should govern the next allocation?".into(),
                objective: "Reuse only independently verified learning.".into(),
                expected_outcomes: vec![ExpectedOutcome {
                    metric: "allocation_quality".into(),
                    direction: OutcomeDirection::Increase,
                    target: None,
                    evaluation_note: "Compare against the prior allocation.".into(),
                }],
                alternatives: vec![
                    DecisionAlternative {
                        key: "current".into(),
                        label: "Keep current policy".into(),
                    },
                    DecisionAlternative {
                        key: "learned".into(),
                        label: "Apply qualified policy delta".into(),
                    },
                ],
                context_digest: format!("sha256:{}", "f".repeat(64)),
                policy_version: "capacity.v2".into(),
                policy_digest: format!("sha256:{}", "1".repeat(64)),
                outcome_horizon_at: consumer_opened_at + Duration::hours(1),
                opened_at: consumer_opened_at,
            },
        )
        .await
        .unwrap();
    let consumer_stored = decision_repository
        .append(
            company_id,
            consumer_episode_id,
            DecisionCommand::RecordRecommendation(Recommendation {
                option_key: "learned".into(),
                rationale: "The qualified successor evidence supports this delta.".into(),
                confidence: 0.86,
                evidence_refs: vec![format!("improvement_episode:{improvement_id}")],
                recommended_at: consumer_opened_at + Duration::minutes(1),
                model_provenance: None,
            }),
        )
        .await
        .unwrap();
    let mut bind_tx = pool.begin().await.unwrap();
    let influence = PostgresDecisionLearningConsumer::bind_to_recommendation_tx(
        &mut bind_tx,
        company_id,
        consumer_episode_id,
        consumer_stored.head.sequence,
        improvement_id,
        "person:operations-dri",
    )
    .await
    .unwrap();
    bind_tx.commit().await.unwrap();
    assert_eq!(influence.improvement_episode_id, improvement_id);
    assert_eq!(influence.recommendation_sequence, 1);
    assert_eq!(influence.successor_digest, successor.source_digest);

    let mut decision_context_tx = pool.begin().await.unwrap();
    let supplied = PostgresDecisionLearningConsumer::load_for_decision_tx(
        &mut decision_context_tx,
        company_id,
        consumer_episode_id,
    )
    .await
    .unwrap();
    decision_context_tx.commit().await.unwrap();
    assert_eq!(supplied, vec![influence]);

    let mut load_tx = pool.begin().await.unwrap();
    let loaded =
        PostgresImprovementEpisodeRepository::load_tx(&mut load_tx, company_id, improvement_id)
            .await
            .unwrap();
    load_tx.commit().await.unwrap();
    assert_eq!(loaded.evaluations.len(), 1);
    assert_eq!(loaded.promotions.len(), 1);
    assert_eq!(loaded.successor.unwrap().source_cycle_id, cycle_id);

    let other_proposal = Uuid::new_v4();
    let other_eval = Uuid::new_v4();
    sqlx::query("INSERT INTO self_improvement_proposals(id,company_id) VALUES($1,$2)")
        .bind(other_proposal)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO si_eval_runs(id,company_id,proposal_id,stage,result,passed) \
         VALUES($1,$2,$3,'candidate_effect','{}',true)",
    )
    .bind(other_eval)
    .bind(company_id)
    .bind(other_proposal)
    .execute(&pool)
    .await
    .unwrap();
    let mut mismatch_tx = pool.begin().await.unwrap();
    let mismatch = PostgresImprovementEpisodeRepository::bind_evaluation_tx(
        &mut mismatch_tx,
        company_id,
        improvement_id,
        other_eval,
        "person:independent-verifier",
    )
    .await;
    assert!(matches!(
        mismatch,
        Err(ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable)
    ));
}
