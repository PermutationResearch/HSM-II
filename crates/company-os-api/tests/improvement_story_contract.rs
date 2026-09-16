use chrono::{TimeZone, Utc};
use company_os_api::improvement_episodes::{
    ImprovementEvaluationState, ImprovementPromotionState, ImprovementStoryV1,
    ImprovementSuccessorState,
};
use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisodeRoot, ProtectedEvaluator,
};
use company_os_core::improvement_episode_store::{
    ImprovementEvaluationBindingRecord, ImprovementPromotionBindingRecord,
    ImprovementSuccessorBindingRecord, StoredImprovementEpisode,
};
use serde_json::json;
use uuid::Uuid;

fn stored() -> StoredImprovementEpisode {
    StoredImprovementEpisode {
        improvement_key: "capacity:exception-learning".into(),
        root: ImprovementEpisodeRoot {
            episode_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            source_decision_episode_id: Uuid::from_u128(3),
            source_outcome_observation_id: Uuid::from_u128(4),
            learning_proposal_id: Uuid::from_u128(5),
            evaluator: ProtectedEvaluator {
                evaluator_ref: "eval-pack:capacity".into(),
                evaluator_version: "2".into(),
                evaluator_digest: format!("sha256:{}", "a".repeat(64)),
            },
            budget: ImprovementBudget {
                max_trials: 10,
                max_spend_microunits: 1_000_000,
            },
            opened_by: "person:operations-dri".into(),
            opened_at: Utc.with_ymd_and_hms(2026, 9, 14, 12, 0, 0).unwrap(),
        },
        source_outcome_sequence: 3,
        source_outcome_event_hash: format!("sha256:{}", "b".repeat(64)),
        source_outcome_document: json!({"kind":"outcome_observed"}),
        source_outcome_document_digest: format!("sha256:{}", "c".repeat(64)),
        source_learning_sequence: 4,
        source_learning_event_hash: format!("sha256:{}", "d".repeat(64)),
        source_learning_document: json!({"kind":"learning_proposed"}),
        source_learning_document_digest: format!("sha256:{}", "e".repeat(64)),
        evaluations: vec![],
        promotions: vec![],
        successor: None,
    }
}

#[test]
fn story_does_not_confuse_a_learning_proposal_with_promotion() {
    let story = ImprovementStoryV1::try_from_stored(stored()).unwrap();

    assert_eq!(
        story.evaluation_state,
        ImprovementEvaluationState::NotLinked
    );
    assert_eq!(story.promotion_state, ImprovementPromotionState::NotLinked);
    assert_eq!(story.successor_state, ImprovementSuccessorState::NotLinked);
    assert!(!story.has_promotion_authority);
}

#[test]
fn story_closes_only_when_canonical_successor_evidence_is_bound() {
    let mut episode = stored();
    episode
        .evaluations
        .push(ImprovementEvaluationBindingRecord {
            binding_id: Uuid::from_u128(10),
            source_eval_run_id: Uuid::from_u128(11),
            source_document: json!({"passed":true}),
            source_digest: format!("sha256:{}", "f".repeat(64)),
            bound_by: "person:verifier".into(),
            bound_at: Utc.with_ymd_and_hms(2026, 9, 14, 12, 1, 0).unwrap(),
        });
    episode.promotions.push(ImprovementPromotionBindingRecord {
        binding_id: Uuid::from_u128(12),
        source_promotion_id: Uuid::from_u128(13),
        promoted_skill_id: Uuid::from_u128(14),
        source_document: json!({"status":"promoted"}),
        source_digest: format!("sha256:{}", "1".repeat(64)),
        bound_by: "person:operations-dri".into(),
        bound_at: Utc.with_ymd_and_hms(2026, 9, 14, 12, 2, 0).unwrap(),
    });
    episode.successor = Some(ImprovementSuccessorBindingRecord {
        binding_id: Uuid::from_u128(15),
        source_cycle_id: Uuid::from_u128(16),
        promoted_skill_id: Uuid::from_u128(14),
        exposure_run_id: Uuid::from_u128(17),
        outcome_apply_id: Uuid::from_u128(18),
        source_document: json!({
            "evidence_digest":"observed",
            "promotion_id":Uuid::from_u128(13),
        }),
        source_digest: format!("sha256:{}", "2".repeat(64)),
        bound_by: "person:operations-dri".into(),
        bound_at: Utc.with_ymd_and_hms(2026, 9, 14, 12, 3, 0).unwrap(),
    });

    let story = ImprovementStoryV1::try_from_stored(episode).unwrap();

    assert_eq!(story.evaluation_state, ImprovementEvaluationState::Passed);
    assert_eq!(story.promotion_state, ImprovementPromotionState::Promoted);
    assert_eq!(story.successor_state, ImprovementSuccessorState::Observed);
    assert!(story.learning_loop_closed);
    assert!(!story.has_promotion_authority);
}
