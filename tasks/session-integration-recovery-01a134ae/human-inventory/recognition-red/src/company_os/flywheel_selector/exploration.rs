use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::BigDecimal;
use std::collections::BTreeSet;
use std::str::FromStr;
use uuid::Uuid;

use super::FlywheelRecommendation;

pub(crate) const EXPLORATION_POLICY_VERSION: &str = "hsm.flywheel.exploration-policy.v1";
pub(crate) const FEATURE_SCHEMA_VERSION: &str = "hsm.flywheel.exploration-features.v1";
pub(crate) const ACTION_IDENTITY_VERSION: &str = "hsm.flywheel.task-choice.uuid.v1";
pub(crate) const RNG_ALGORITHM: &str = "sha256-counter-v1";
pub(crate) const CANARY_RNG_ALGORITHM: &str = "sha256-counter-v2";
pub(crate) const CANARY_POLICY_VERSION: &str = "hsm.flywheel.near-tie-canary.v1";
pub(crate) const CANARY_RISK_STRATUM: &str =
    "low-risk-no-urgent-deadline-no-capability-budget-headroom-v1";

#[derive(Clone, Debug)]
pub(crate) struct ProposedPropensity {
    pub task_id: Uuid,
    pub rank: i16,
    pub probability: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ExplorationProposal {
    pub company_id: Uuid,
    pub policy_version: String,
    pub feature_schema_version: String,
    pub action_identity_version: String,
    pub policy_body: Value,
    pub policy_hash: String,
    pub expires_at: DateTime<Utc>,
    pub assignment_mode: String,
    pub rng_algorithm: Option<String>,
    pub rng_seed: Option<String>,
    pub rng_draw: Option<String>,
    pub propensities: Vec<ProposedPropensity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EffectivePropensity {
    pub task_id: Uuid,
    pub rank: i16,
    pub probability: String,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct EffectiveExplorationAssignment {
    pub policy_version: String,
    pub feature_schema_version: String,
    pub action_identity_version: String,
    pub policy_snapshot: Value,
    pub policy_hash: String,
    pub assignment_mode: String,
    pub fallback_reason: Option<String>,
    pub rng_algorithm: Option<String>,
    pub rng_seed: Option<String>,
    pub rng_draw: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub operator_response: String,
    pub propensities: Vec<EffectivePropensity>,
}

fn sha256_hex(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn is_lower_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(crate) fn policy_hash(policy_body: &Value) -> String {
    sha256_hex(&policy_body.to_string())
}

/// Canonical `sha256-counter-v1` draw. The first 56 digest bits are scaled
/// down to an exact 18-place decimal in [0,1). The digest binds the supplied
/// seed to the tenant, selected action, ordered immutable slate, context, and
/// policy so a seed/draw pair cannot be replayed against another decision.
pub(crate) fn rng_draw_for_evidence(
    company_id: Uuid,
    selected_task_id: Uuid,
    candidates: &[Uuid],
    context_digest: &str,
    policy_digest: &str,
    seed: &str,
) -> Option<String> {
    if candidates.is_empty()
        || !is_lower_hex_digest(context_digest)
        || !is_lower_hex_digest(policy_digest)
        || !is_lower_hex_digest(seed)
    {
        return None;
    }
    let candidate_identity = candidates
        .iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let binding = format!(
        "hsm.flywheel.sha256-counter-v1\ncompany_id={company_id}\nselected_task_id={selected_task_id}\ncontext_digest={context_digest}\npolicy_hash={policy_digest}\nseed={seed}\ncandidates={candidate_identity}"
    );
    let digest = Sha256::digest(binding.as_bytes());
    let counter = digest[..7]
        .iter()
        .fold(0_u64, |value, byte| (value << 8) | u64::from(*byte));
    const SCALE: u128 = 1_000_000_000_000_000_000;
    const COUNTER_SPACE: u128 = 1_u128 << 56;
    let scaled = u128::from(counter) * SCALE / COUNTER_SPACE;
    Some(format!("0.{scaled:018}"))
}

pub(crate) fn score_components_digest(candidate: &FlywheelRecommendation) -> String {
    // score_components is plain &'static str/i64/i64/String fields, which serde_json
    // can always serialize; a failure here would mean this digest silently degraded
    // to the digest of an empty array, indistinguishable from a genuinely-empty
    // candidate and corrupting the RNG-binding slate/canary identity digests that
    // depend on it. Fail loudly instead of substituting a different value.
    let components = serde_json::to_value(&candidate.score_components)
        .expect("score_components fields are plain strings/integers and always serialize");
    sha256_hex(&components.to_string())
}

/// Immutable task-choice slate identity used by the live canary RNG. Unlike
/// the selected-task context digest, this value is available before drawing an
/// action and therefore does not create a circular "choose, then prove the
/// choice generated itself" dependency.
pub(crate) fn canary_slate_context_digest(
    company_id: Uuid,
    candidates: &[FlywheelRecommendation],
) -> Option<String> {
    if candidates.len() < 2 || candidates.len() > 50 {
        return None;
    }
    let identity = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            format!(
                "{}:{}:{}:{}:{}:{}:{}",
                index + 1,
                candidate.task_id,
                candidate.score,
                score_components_digest(candidate),
                candidate.capability_fit,
                candidate.bead_evidence.status,
                candidate
                    .bead_evidence
                    .snapshot_digest
                    .as_deref()
                    .unwrap_or("-")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    Some(sha256_hex(&format!(
        "hsm.flywheel.canary-slate-context-v1\ncompany_id={company_id}\ncandidates={identity}"
    )))
}

/// Canonical canary draw. Version 2 binds the seed to the ordered immutable
/// slate rather than to the action ultimately drawn, so exact 0.9/0.1 action
/// probabilities are identifiable and independently reproducible.
pub(crate) fn rng_draw_for_canary_evidence(
    company_id: Uuid,
    candidates: &[FlywheelRecommendation],
    slate_context_digest: &str,
    policy_digest: &str,
    seed: &str,
) -> Option<String> {
    if !is_lower_hex_digest(slate_context_digest)
        || !is_lower_hex_digest(policy_digest)
        || !is_lower_hex_digest(seed)
    {
        return None;
    }
    let candidate_identity = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            format!(
                "{}:{}:{}:{}:{}:{}:{}",
                index + 1,
                candidate.task_id,
                candidate.score,
                score_components_digest(candidate),
                candidate.capability_fit,
                candidate.bead_evidence.status,
                candidate
                    .bead_evidence
                    .snapshot_digest
                    .as_deref()
                    .unwrap_or("-")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let binding = format!(
        "hsm.flywheel.sha256-counter-v2\ncompany_id={company_id}\nslate_context_digest={slate_context_digest}\npolicy_hash={policy_digest}\nseed={seed}\ncandidates={candidate_identity}"
    );
    let digest = Sha256::digest(binding.as_bytes());
    let counter = digest[..7]
        .iter()
        .fold(0_u64, |value, byte| (value << 8) | u64::from(*byte));
    const SCALE: u128 = 1_000_000_000_000_000_000;
    const COUNTER_SPACE: u128 = 1_u128 << 56;
    let scaled = u128::from(counter) * SCALE / COUNTER_SPACE;
    Some(format!("0.{scaled:018}"))
}

pub(crate) fn canary_index_for_draw(draw: &str) -> Option<usize> {
    let digits = draw.strip_prefix("0.")?;
    if digits.len() != 18 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let scaled = digits.parse::<u64>().ok()?;
    (scaled < 1_000_000_000_000_000_000).then_some(usize::from(scaled >= 900_000_000_000_000_000))
}

fn deterministic_shadow(
    candidates: &[Uuid],
    selected_task_id: Uuid,
    decision_time: DateTime<Utc>,
    reason: &str,
) -> EffectiveExplorationAssignment {
    let body = json!({
        "schema": EXPLORATION_POLICY_VERSION,
        "feature_schema_version": FEATURE_SCHEMA_VERSION,
        "action_identity_version": ACTION_IDENTITY_VERSION,
        "mode": "deterministic_shadow",
        "exploration_enabled": false,
    });
    EffectiveExplorationAssignment {
        policy_version: EXPLORATION_POLICY_VERSION.into(),
        feature_schema_version: FEATURE_SCHEMA_VERSION.into(),
        action_identity_version: ACTION_IDENTITY_VERSION.into(),
        policy_snapshot: body.clone(),
        policy_hash: policy_hash(&body),
        assignment_mode: "deterministic_shadow".into(),
        fallback_reason: Some(reason.into()),
        rng_algorithm: None,
        rng_seed: None,
        rng_draw: None,
        expires_at: decision_time + Duration::hours(24),
        operator_response: "not_requested_shadow_only".into(),
        propensities: candidates
            .iter()
            .enumerate()
            .map(|(index, task_id)| EffectivePropensity {
                task_id: *task_id,
                rank: (index + 1) as i16,
                probability: if *task_id == selected_task_id {
                    "1.000000000000000000".into()
                } else {
                    "0.000000000000000000".into()
                },
                selected: *task_id == selected_task_id,
            })
            .collect(),
    }
}

pub(crate) fn evaluate_assignment(
    company_id: Uuid,
    selected_task_id: Uuid,
    candidates: &[Uuid],
    context_digest: &str,
    decision_time: DateTime<Utc>,
    proposal: Option<&ExplorationProposal>,
) -> EffectiveExplorationAssignment {
    let fallback =
        |reason: &str| deterministic_shadow(candidates, selected_task_id, decision_time, reason);
    if candidates.is_empty()
        || !candidates.contains(&selected_task_id)
        || candidates.iter().copied().collect::<BTreeSet<_>>().len() != candidates.len()
    {
        return fallback("invalid_candidate_slate");
    }
    let Some(proposal) = proposal else {
        return fallback("exploration_disabled");
    };
    if proposal.company_id != company_id {
        return fallback("cross_tenant_policy");
    }
    if proposal.expires_at <= decision_time {
        return fallback("stale_policy");
    }
    if proposal.action_identity_version != ACTION_IDENTITY_VERSION {
        return fallback("identity_version_mismatch");
    }
    if proposal.policy_version != EXPLORATION_POLICY_VERSION {
        return fallback("policy_version_mismatch");
    }
    if proposal.feature_schema_version != FEATURE_SCHEMA_VERSION {
        return fallback("feature_schema_version_mismatch");
    }
    if proposal.policy_body.get("schema").and_then(Value::as_str)
        != Some(proposal.policy_version.as_str())
        || proposal
            .policy_body
            .get("feature_schema_version")
            .and_then(Value::as_str)
            != Some(proposal.feature_schema_version.as_str())
        || proposal
            .policy_body
            .get("action_identity_version")
            .and_then(Value::as_str)
            != Some(proposal.action_identity_version.as_str())
        || proposal.policy_body.get("mode").and_then(Value::as_str)
            != Some(proposal.assignment_mode.as_str())
    {
        return fallback("policy_snapshot_mismatch");
    }
    if proposal.policy_hash != policy_hash(&proposal.policy_body) {
        return fallback("policy_hash_mismatch");
    }
    let Some(seed) = proposal.rng_seed.as_deref() else {
        return fallback("unverifiable_randomness");
    };
    let expected_draw = rng_draw_for_evidence(
        company_id,
        selected_task_id,
        candidates,
        context_digest,
        &proposal.policy_hash,
        seed,
    );
    if proposal.assignment_mode != "randomized_shadow"
        || proposal.rng_algorithm.as_deref() != Some(RNG_ALGORITHM)
        || proposal.rng_draw.as_deref() != expected_draw.as_deref()
    {
        return fallback("unverifiable_randomness");
    }
    let zero = BigDecimal::from(0);
    let one = BigDecimal::from(1);
    let draw = proposal
        .rng_draw
        .as_deref()
        .and_then(|value| BigDecimal::from_str(value).ok());
    if !draw
        .as_ref()
        .is_some_and(|value| value >= &zero && value < &one)
    {
        return fallback("unverifiable_randomness");
    }
    if proposal.propensities.len() != candidates.len() {
        return fallback("malformed_propensities");
    }
    let mut seen = BTreeSet::new();
    let mut sum = BigDecimal::from(0);
    let mut selected_support = None;
    let mut effective = Vec::with_capacity(candidates.len());
    let mut cumulative = BigDecimal::from(0);
    let mut drawn_task_id = None;
    let draw = draw.expect("validated draw");
    for (index, expected_task_id) in candidates.iter().enumerate() {
        let Some(candidate) = proposal.propensities.get(index) else {
            return fallback("malformed_propensities");
        };
        let decimal_shape_is_bounded =
            candidate
                .probability
                .split_once('.')
                .is_some_and(|(whole, fraction)| {
                    matches!(whole, "0" | "1")
                        && fraction.len() == 18
                        && fraction.bytes().all(|byte| byte.is_ascii_digit())
                });
        let parsed = BigDecimal::from_str(&candidate.probability).ok();
        if candidate.task_id != *expected_task_id
            || candidate.rank != (index + 1) as i16
            || !seen.insert(candidate.task_id)
            || !decimal_shape_is_bounded
            || !parsed
                .as_ref()
                .is_some_and(|value| value >= &zero && value <= &one)
        {
            return fallback("malformed_propensities");
        }
        let parsed = parsed.expect("validated decimal");
        sum += parsed.clone();
        cumulative += parsed.clone();
        if drawn_task_id.is_none() && draw < cumulative {
            drawn_task_id = Some(candidate.task_id);
        }
        let selected = candidate.task_id == selected_task_id;
        if selected {
            selected_support = Some(parsed.clone());
        }
        effective.push(EffectivePropensity {
            task_id: candidate.task_id,
            rank: candidate.rank,
            probability: candidate.probability.clone(),
            selected,
        });
    }
    let tolerance = BigDecimal::from_str("0.000000000001").expect("constant decimal");
    let delta = if sum >= one {
        sum - BigDecimal::from(1)
    } else {
        BigDecimal::from(1) - sum
    };
    if delta > tolerance
        || selected_support.is_none_or(|value| value <= zero)
        || drawn_task_id != Some(selected_task_id)
    {
        return fallback("malformed_propensities");
    }

    EffectiveExplorationAssignment {
        policy_version: proposal.policy_version.clone(),
        feature_schema_version: proposal.feature_schema_version.clone(),
        action_identity_version: proposal.action_identity_version.clone(),
        policy_snapshot: proposal.policy_body.clone(),
        policy_hash: proposal.policy_hash.clone(),
        assignment_mode: proposal.assignment_mode.clone(),
        fallback_reason: None,
        rng_algorithm: proposal.rng_algorithm.clone(),
        rng_seed: proposal.rng_seed.clone(),
        rng_draw: proposal.rng_draw.clone(),
        expires_at: proposal.expires_at,
        operator_response: "not_requested_shadow_only".into(),
        propensities: effective,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_proposal(
        company_id: Uuid,
        candidates: &[Uuid],
        context_digest: &str,
        decision_time: DateTime<Utc>,
    ) -> ExplorationProposal {
        let body = json!({
            "schema": EXPLORATION_POLICY_VERSION,
            "feature_schema_version": FEATURE_SCHEMA_VERSION,
            "action_identity_version": ACTION_IDENTITY_VERSION,
            "mode": "randomized_shadow",
        });
        let policy_digest = policy_hash(&body);
        let seed = (0..16)
            .map(|digit| format!("{digit:x}").repeat(64))
            .find(|seed| {
                rng_draw_for_evidence(
                    company_id,
                    candidates[0],
                    candidates,
                    context_digest,
                    &policy_digest,
                    seed,
                )
                .and_then(|draw| draw.parse::<f64>().ok())
                .is_some_and(|draw| draw < 0.9)
            })
            .expect("one deterministic seed must select the first 0.9 bucket");
        let rng_draw = rng_draw_for_evidence(
            company_id,
            candidates[0],
            candidates,
            context_digest,
            &policy_digest,
            &seed,
        )
        .expect("valid bound RNG evidence");
        ExplorationProposal {
            company_id,
            policy_version: EXPLORATION_POLICY_VERSION.into(),
            feature_schema_version: FEATURE_SCHEMA_VERSION.into(),
            action_identity_version: ACTION_IDENTITY_VERSION.into(),
            policy_hash: policy_digest,
            policy_body: body,
            expires_at: decision_time + Duration::hours(1),
            assignment_mode: "randomized_shadow".into(),
            rng_algorithm: Some(RNG_ALGORITHM.into()),
            rng_seed: Some(seed),
            rng_draw: Some(rng_draw),
            propensities: vec![
                ProposedPropensity {
                    task_id: candidates[0],
                    rank: 1,
                    probability: "0.900000000000000000".into(),
                },
                ProposedPropensity {
                    task_id: candidates[1],
                    rank: 2,
                    probability: "0.100000000000000000".into(),
                },
            ],
        }
    }

    #[test]
    fn exploration_invalid_inputs_fail_to_deterministic_shadow() {
        let company_id = Uuid::new_v4();
        let candidates = vec![Uuid::new_v4(), Uuid::new_v4()];
        let context_digest = "c".repeat(64);
        let decision_time = Utc::now();

        let mut malformed = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        malformed.propensities[1].probability = "0.200000000000000000".into();
        let mut cross_tenant =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        cross_tenant.company_id = Uuid::new_v4();
        let mut stale = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        stale.expires_at = decision_time;
        let mut wrong_identity =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        wrong_identity.action_identity_version = "mutable-name.v0".into();
        let mut unverifiable =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        unverifiable.policy_hash = "0".repeat(64);
        let mut mismatched_snapshot =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        mismatched_snapshot.policy_body["action_identity_version"] = json!("mutable-name.v0");
        mismatched_snapshot.policy_hash = policy_hash(&mismatched_snapshot.policy_body);

        for (proposal, expected) in [
            (malformed, "malformed_propensities"),
            (cross_tenant, "cross_tenant_policy"),
            (stale, "stale_policy"),
            (wrong_identity, "identity_version_mismatch"),
            (unverifiable, "policy_hash_mismatch"),
            (mismatched_snapshot, "policy_snapshot_mismatch"),
        ] {
            let assignment = evaluate_assignment(
                company_id,
                candidates[0],
                &candidates,
                &context_digest,
                decision_time,
                Some(&proposal),
            );
            assert_eq!(assignment.assignment_mode, "deterministic_shadow");
            assert_eq!(assignment.fallback_reason.as_deref(), Some(expected));
            assert_eq!(assignment.operator_response, "not_requested_shadow_only");
            assert_eq!(
                assignment.propensities[0].probability,
                "1.000000000000000000"
            );
            assert_eq!(
                assignment.propensities[1].probability,
                "0.000000000000000000"
            );
        }
    }

    /// Bead `hsm-agent-flywheel-operator-rollout-bat.1.2`: "Every policy may
    /// choose only inside an immutable slate already filtered by capability,
    /// evidence freshness, tenancy, dependencies, holds, human gates, budgets,
    /// capacity, model/tool allowlists, and safety policy."
    ///
    /// That containment is currently true by construction — every path returns
    /// propensities built from `candidates`, and every rejection funnels into
    /// `deterministic_shadow`, which is also built from `candidates`. Nothing
    /// asserted it, so a future edit that computed a task id from the *policy*
    /// rather than the slate would be a silent eligibility bypass: exploration
    /// would nominate work the eligibility filter had already excluded, and the
    /// existing tests would still pass because they only check the two
    /// well-formed candidates they seeded.
    ///
    /// This drives every reachable outcome — the valid randomized path, each
    /// distinct fallback reason, and the degenerate inputs — and asserts the
    /// same containment property for all of them.
    #[test]
    fn exploration_can_never_nominate_a_task_outside_its_slate() {
        let company_id = Uuid::new_v4();
        let candidates = vec![Uuid::new_v4(), Uuid::new_v4()];
        let slate: BTreeSet<Uuid> = candidates.iter().copied().collect();
        let context_digest = "c".repeat(64);
        let decision_time = Utc::now();
        let foreign_task = Uuid::new_v4();

        // A policy that names a task the eligibility filter excluded is the
        // exact attack this invariant exists to stop.
        //
        // The foreign id goes in a NON-selected slot, and the rest of the
        // proposal is left well-formed on purpose. Smuggling it into the
        // selected slot instead would be caught by the selected-support check
        // further down, so such a case would pass this test even if the
        // slate binding were removed — it would prove nothing about
        // containment. Here the only thing standing between the policy and the
        // output is the candidate/slate comparison itself.
        let mut smuggled = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        smuggled.propensities[0].probability = "1.000000000000000000".into();
        smuggled.propensities[1].task_id = foreign_task;
        smuggled.propensities[1].probability = "0.000000000000000000".into();

        let mut cross_tenant =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        cross_tenant.company_id = Uuid::new_v4();
        let mut stale = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        stale.expires_at = decision_time;
        let mut no_seed = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        no_seed.rng_seed = None;
        let mut wrong_len = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        wrong_len.propensities.pop();

        let proposals: Vec<Option<ExplorationProposal>> = vec![
            None,
            Some(valid_proposal(
                company_id,
                &candidates,
                &context_digest,
                decision_time,
            )),
            Some(smuggled),
            Some(cross_tenant),
            Some(stale),
            Some(no_seed),
            Some(wrong_len),
        ];

        for (index, proposal) in proposals.iter().enumerate() {
            let assignment = evaluate_assignment(
                company_id,
                candidates[0],
                &candidates,
                &context_digest,
                decision_time,
                proposal.as_ref(),
            );
            let nominated: BTreeSet<Uuid> = assignment
                .propensities
                .iter()
                .map(|propensity| propensity.task_id)
                .collect();
            assert_eq!(
                nominated, slate,
                "case {index}: exploration must range over exactly the slate"
            );
            assert!(
                !nominated.contains(&foreign_task),
                "case {index}: a task outside the slate reached the assignment"
            );
            // Whatever it selects must also be in the slate, and exactly one
            // thing can carry the selection.
            let selected: Vec<Uuid> = assignment
                .propensities
                .iter()
                .filter(|propensity| propensity.selected)
                .map(|propensity| propensity.task_id)
                .collect();
            assert_eq!(selected.len(), 1, "case {index}: exactly one selection");
            assert!(
                slate.contains(&selected[0]),
                "case {index}: selected a task outside the slate"
            );
        }
    }

    /// Degenerate slates must fail closed rather than fabricate a choice.
    #[test]
    fn exploration_refuses_an_empty_or_inconsistent_slate() {
        let company_id = Uuid::new_v4();
        let task = Uuid::new_v4();
        let context_digest = "c".repeat(64);
        let decision_time = Utc::now();

        // Empty slate.
        let empty =
            evaluate_assignment(company_id, task, &[], &context_digest, decision_time, None);
        assert_eq!(
            empty.fallback_reason.as_deref(),
            Some("invalid_candidate_slate")
        );
        assert!(empty.propensities.is_empty(), "no slate, no nomination");

        // Selected task is not in its own slate.
        let outside = evaluate_assignment(
            company_id,
            task,
            &[Uuid::new_v4()],
            &context_digest,
            decision_time,
            None,
        );
        assert_eq!(
            outside.fallback_reason.as_deref(),
            Some("invalid_candidate_slate")
        );

        // Duplicated candidate: a repeated task would let one action carry two
        // propensities and double its effective weight.
        let duplicated = evaluate_assignment(
            company_id,
            task,
            &[task, task],
            &context_digest,
            decision_time,
            None,
        );
        assert_eq!(
            duplicated.fallback_reason.as_deref(),
            Some("invalid_candidate_slate")
        );
    }

    #[test]
    fn exploration_valid_shadow_policy_preserves_exact_propensities_and_rng_evidence() {
        let company_id = Uuid::new_v4();
        let candidates = vec![Uuid::new_v4(), Uuid::new_v4()];
        let context_digest = "c".repeat(64);
        let decision_time = Utc::now();
        let proposal = valid_proposal(company_id, &candidates, &context_digest, decision_time);
        let assignment = evaluate_assignment(
            company_id,
            candidates[0],
            &candidates,
            &context_digest,
            decision_time,
            Some(&proposal),
        );
        assert_eq!(assignment.assignment_mode, "randomized_shadow");
        assert_eq!(assignment.fallback_reason, None);
        assert_eq!(
            assignment.rng_algorithm.as_deref(),
            Some("sha256-counter-v1")
        );
        assert_eq!(assignment.rng_seed.as_deref(), proposal.rng_seed.as_deref());
        assert_eq!(assignment.rng_draw.as_deref(), proposal.rng_draw.as_deref());
        assert_eq!(assignment.policy_hash, proposal.policy_hash);
        assert_eq!(assignment.policy_snapshot, proposal.policy_body);
        assert_eq!(
            assignment.propensities[0].probability,
            "0.900000000000000000"
        );
        assert_eq!(
            assignment.propensities[1].probability,
            "0.100000000000000000"
        );
        assert!(assignment.propensities[0].selected);
        assert!(!assignment.propensities[1].selected);
    }

    #[test]
    fn exploration_rejects_noncanonical_or_contradictory_rng_evidence() {
        let company_id = Uuid::new_v4();
        let candidates = vec![Uuid::new_v4(), Uuid::new_v4()];
        let context_digest = "c".repeat(64);
        let decision_time = Utc::now();

        let mut uppercase_seed =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        uppercase_seed.rng_seed = Some("A".repeat(64));
        let mut contradictory_seed =
            valid_proposal(company_id, &candidates, &context_digest, decision_time);
        contradictory_seed.rng_seed = Some("b".repeat(64));

        for proposal in [uppercase_seed, contradictory_seed] {
            let assignment = evaluate_assignment(
                company_id,
                candidates[0],
                &candidates,
                &context_digest,
                decision_time,
                Some(&proposal),
            );
            assert_eq!(assignment.assignment_mode, "deterministic_shadow");
            assert_eq!(
                assignment.fallback_reason.as_deref(),
                Some("unverifiable_randomness")
            );
            assert!(assignment.rng_seed.is_none());
            assert!(assignment.rng_draw.is_none());
        }
    }

    fn canary_candidate(task_id: Uuid, score: i64) -> FlywheelRecommendation {
        FlywheelRecommendation {
            task_id,
            title: "low-risk canary task".into(),
            agent_ref: None,
            score,
            score_components: vec![super::super::ScoreComponent {
                name: "priority",
                value: 0,
                contribution: 0,
                detail: "task priority × 10".into(),
            }],
            required_skills: vec![],
            matched_skills: vec![],
            capability_fit: "not_required".into(),
            bead_evidence: super::super::BeadEvidenceProjection {
                status: "not_linked".into(),
                bead_id: None,
                snapshot_digest: None,
                captured_at: None,
                expires_at: None,
                source_revision: None,
                gate_summary: None,
                capacity_summary: None,
            },
            advisory_context_digest: None,
            advisory_context: None,
            selector_version: super::super::SELECTOR_VERSION,
            evaluated_at: Utc::now(),
            advisory_only: true,
            canary: None,
        }
    }

    #[test]
    fn canary_rng_is_bound_to_ordered_slate_without_selected_action_circularity() {
        let company_id = Uuid::new_v4();
        let first = canary_candidate(Uuid::new_v4(), 10);
        let second = canary_candidate(Uuid::new_v4(), 9);
        let candidates = vec![first.clone(), second.clone()];
        let slate_digest = canary_slate_context_digest(company_id, &candidates).unwrap();
        let policy_digest = "a".repeat(64);
        let seed = "b".repeat(64);
        let draw = rng_draw_for_canary_evidence(
            company_id,
            &candidates,
            &slate_digest,
            &policy_digest,
            &seed,
        )
        .unwrap();
        assert_eq!(draw.len(), 20);
        assert!(draw.starts_with("0."));
        assert_eq!(
            rng_draw_for_canary_evidence(
                company_id,
                &candidates,
                &slate_digest,
                &policy_digest,
                &seed,
            )
            .as_deref(),
            Some(draw.as_str())
        );

        let reversed = vec![second, first];
        assert_ne!(
            canary_slate_context_digest(company_id, &reversed).unwrap(),
            slate_digest
        );
        assert_ne!(
            rng_draw_for_canary_evidence(
                company_id,
                &reversed,
                &canary_slate_context_digest(company_id, &reversed).unwrap(),
                &policy_digest,
                &seed,
            )
            .unwrap(),
            draw
        );
    }

    #[test]
    fn canary_bucket_boundary_uses_exact_fixed_decimal_arithmetic() {
        assert_eq!(canary_index_for_draw("0.899999999999999994"), Some(0));
        assert_eq!(canary_index_for_draw("0.899999999999999999"), Some(0));
        assert_eq!(canary_index_for_draw("0.900000000000000000"), Some(1));
        assert_eq!(canary_index_for_draw("0.999999999999999999"), Some(1));
        assert_eq!(canary_index_for_draw("0.90000000000000000"), None);
        assert_eq!(canary_index_for_draw("1.000000000000000000"), None);
    }
}
