//! One-shot CASS-style skill distillation from experiences (heuristic path in `SkillBank`).

use hyper_stigmergy::hyper_stigmergy::{Experience, ExperienceOutcome};
use hyper_stigmergy::SkillBank;

#[test]
fn distill_from_experiences_produces_distilled_skills() {
    let mut bank = SkillBank::new_with_seeds();
    let base = "hypergraph telemetry company os sse proof";
    let experiences: Vec<Experience> = (0..3)
        .map(|i| Experience {
            id: i,
            description: format!("operator message {i}"),
            context: base.to_string(),
            abstract_l0: None,
            overview_l1: None,
            outcome: ExperienceOutcome::Positive {
                coherence_delta: 0.2,
            },
            timestamp: 1,
            tick: i as u64,
            embedding: None,
            skill_ids: Vec::new(),
        })
        .collect();
    let out = bank.distill_from_experiences(&experiences, &[]);
    assert!(
        out.new_skills > 0,
        "expected at least one distilled skill; got {:?}",
        out
    );
}
