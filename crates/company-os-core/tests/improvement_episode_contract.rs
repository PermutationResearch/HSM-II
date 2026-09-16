use chrono::{TimeZone, Utc};
use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisode, ImprovementEpisodeRoot, ProtectedEvaluator,
};
use uuid::Uuid;

fn root() -> ImprovementEpisodeRoot {
    ImprovementEpisodeRoot {
        episode_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        source_decision_episode_id: Uuid::from_u128(3),
        source_outcome_observation_id: Uuid::from_u128(4),
        learning_proposal_id: Uuid::from_u128(5),
        evaluator: ProtectedEvaluator {
            evaluator_ref: "company-eval-pack:inventory:v4".into(),
            evaluator_version: "4".into(),
            evaluator_digest: format!("sha256:{}", "a".repeat(64)),
        },
        budget: ImprovementBudget {
            max_trials: 12,
            max_spend_microunits: 5_000_000,
        },
        opened_by: "person:inventory-dri".into(),
        opened_at: Utc.with_ymd_and_hms(2026, 9, 14, 12, 0, 0).unwrap(),
    }
}

#[test]
fn opening_seals_the_learning_source_evaluator_and_budget() {
    let episode = ImprovementEpisode::open(root()).expect("valid improvement episode");
    let snapshot = episode.snapshot();

    assert_eq!(snapshot.learning_proposal_id, Uuid::from_u128(5));
    assert_eq!(snapshot.evaluator.evaluator_version, "4");
    assert_eq!(snapshot.budget.max_trials, 12);
    assert!(!snapshot.has_promotion_authority);
}

#[test]
fn opening_rejects_unverifiable_evaluator_identity() {
    let mut input = root();
    input.evaluator.evaluator_digest = "latest".into();

    let error = ImprovementEpisode::open(input)
        .expect_err("an evaluator must be pinned to immutable content identity");

    assert_eq!(error.code, "invalid_evaluator_digest");
}

#[test]
fn opening_rejects_an_unbounded_improvement_search() {
    let mut input = root();
    input.budget.max_trials = 0;

    let error = ImprovementEpisode::open(input)
        .expect_err("an improvement episode must declare a finite search budget");

    assert_eq!(error.code, "invalid_improvement_budget");
}
