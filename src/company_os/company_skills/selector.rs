//! Advisory Open JEV selection over governed Company Skills.
//!
//! The selector owns candidate reduction and decision interpretation. Database
//! eligibility and HTTP admission remain with the Company Skills adapter so
//! callers cannot use this module to turn a recommendation into authority.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::llm::{JudgeClient, JudgeProvider, JudgeRequest, JudgeResponse};

const NONE_OPTION: &str = "__none__";
const MAX_JEV_SKILLS: usize = 7;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SkillSelectionContext {
    /// The current user request or task that needs capabilities.
    pub request: String,
    /// Bounded, caller-supplied workspace/session context. This is evidence,
    /// not authorization, and is sent to the local Open JEV process.
    #[serde(default)]
    pub context: Value,
    /// Explicit skill slugs are resolved deterministically and never sent to a
    /// probabilistic judge.
    #[serde(default)]
    pub explicit_skills: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillCandidate {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing)]
    pub body: String,
    pub version: String,
    pub content_sha256: String,
    pub governance_class: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillCandidateEvidence {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub version: String,
    pub content_sha256: String,
    pub governance_class: String,
    pub prefilter_score: u32,
    pub matched_terms: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankedSkill {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub version: String,
    pub content_sha256: String,
    pub governance_class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probability: Option<f64>,
    pub prefilter_score: u32,
    pub matched_terms: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillSelectionDecision {
    pub schema: &'static str,
    pub mode: &'static str,
    pub advisory_only: bool,
    pub abstained: bool,
    pub request_digest: String,
    pub eligible_roster_digest: String,
    pub candidate_set_digest: String,
    pub candidates: Vec<SkillCandidateEvidence>,
    pub selected_skills: Vec<RankedSkill>,
    pub ranking: Vec<RankedSkill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<JudgeProvider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judge_choice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_distribution: Option<BTreeMap<String, f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub none_probability: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SkillSelectorError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("Open JEV selector is unavailable: {0}")]
    Unavailable(#[source] anyhow::Error),
    #[error("Open JEV skill selection failed: {0}")]
    Judge(#[source] anyhow::Error),
}

impl SkillSelectorError {
    pub(crate) fn is_invalid_input(&self) -> bool {
        matches!(self, Self::InvalidInput(_))
    }

    pub(crate) fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

#[derive(Clone)]
struct ScoredCandidate {
    candidate: SkillCandidate,
    score: u32,
    matched_terms: Vec<String>,
}

/// Recommend governed skills through Open JEV. Explicit skill requests and an
/// empty eligible roster return before constructing a judge client.
pub(crate) async fn recommend(
    request: SkillSelectionContext,
    candidates: Vec<SkillCandidate>,
) -> Result<SkillSelectionDecision, SkillSelectorError> {
    recommend_with(request, candidates, |judge_request| async move {
        let judge = JudgeClient::openjev_from_env().map_err(SkillSelectorError::Unavailable)?;
        judge
            .judge(judge_request)
            .await
            .map_err(SkillSelectorError::Judge)
    })
    .await
}

async fn recommend_with<F, Fut>(
    request: SkillSelectionContext,
    candidates: Vec<SkillCandidate>,
    invoke_judge: F,
) -> Result<SkillSelectionDecision, SkillSelectorError>
where
    F: FnOnce(JudgeRequest) -> Fut,
    Fut: Future<Output = Result<JudgeResponse, SkillSelectorError>>,
{
    validate_context(&request)?;
    validate_candidates(&candidates)?;

    let state = json!({
        "request": request.request.trim(),
        "context": request.context,
    });
    let state_text = serde_json::to_string(&state)
        .map_err(|error| SkillSelectorError::InvalidInput(error.to_string()))?;
    if state_text.chars().count() > 20_000 {
        return Err(SkillSelectorError::InvalidInput(
            "request and context exceed Open JEV's 20000-character state limit".into(),
        ));
    }
    let request_digest = sha256_bytes(state_text.as_bytes());
    let eligible_roster_digest = digest_candidates(&candidates)?;

    if !request.explicit_skills.is_empty() {
        return explicit_decision(
            &request,
            &candidates,
            request_digest,
            eligible_roster_digest,
        );
    }

    if candidates.is_empty() {
        return Ok(empty_decision(request_digest, eligible_roster_digest));
    }

    let scored = prefilter(&request, candidates);
    let candidate_evidence = scored.iter().map(evidence).collect::<Vec<_>>();
    let candidate_set_digest = digest_json(&candidate_evidence)?;
    let mut choices = BTreeMap::new();
    for scored_candidate in &scored {
        choices.insert(
            scored_candidate.candidate.id.to_string(),
            Value::String(option_description(&scored_candidate.candidate)),
        );
    }
    choices.insert(
        NONE_OPTION.into(),
        Value::String(
            "None of the supplied skills is a good fit. Choose this when the request needs a different capability or the evidence is insufficient."
                .into(),
        ),
    );

    let judged = invoke_judge(JudgeRequest {
        state: Value::String(state_text),
        instructions: "Choose the single Company Skill that best helps with the request. Consider the supplied context and each skill's stated purpose. Choose __none__ when no skill is a good fit. This is advisory routing, not permission to execute the skill.".into(),
        choices,
    })
    .await?;
    finalize_judged(
        judged,
        scored,
        request_digest,
        eligible_roster_digest,
        candidate_set_digest,
        candidate_evidence,
    )
}

fn validate_context(request: &SkillSelectionContext) -> Result<(), SkillSelectorError> {
    if request.request.trim().is_empty() {
        return Err(SkillSelectorError::InvalidInput(
            "request must not be empty".into(),
        ));
    }
    if request.request.chars().count() > 12_000 {
        return Err(SkillSelectorError::InvalidInput(
            "request exceeds 12000 characters".into(),
        ));
    }
    if request.explicit_skills.len() > 32 {
        return Err(SkillSelectorError::InvalidInput(
            "explicitSkills cannot contain more than 32 slugs".into(),
        ));
    }
    if request
        .explicit_skills
        .iter()
        .any(|slug| slug.trim().is_empty() || slug.chars().count() > 200)
    {
        return Err(SkillSelectorError::InvalidInput(
            "explicitSkills contains an empty or overlong slug".into(),
        ));
    }
    Ok(())
}

fn validate_candidates(candidates: &[SkillCandidate]) -> Result<(), SkillSelectorError> {
    let mut ids = BTreeSet::new();
    let mut slugs = BTreeSet::new();
    for candidate in candidates {
        if !ids.insert(candidate.id) {
            return Err(SkillSelectorError::InvalidInput(format!(
                "duplicate candidate id {}",
                candidate.id
            )));
        }
        // Exact match only: `validate_slug` permits mixed-case slugs and the
        // DB uniqueness constraint on (company_id, slug) is case-sensitive,
        // so two promoted skills differing only by case are legal, distinct
        // rows. Lowercasing before the dedup check would treat that legal
        // state as a caller error and fail every recommend call for the
        // company. Only a literal duplicate slug value is rejected here.
        if !slugs.insert(candidate.slug.clone()) {
            return Err(SkillSelectorError::InvalidInput(format!(
                "duplicate candidate slug {}",
                candidate.slug
            )));
        }
    }
    Ok(())
}

fn explicit_decision(
    request: &SkillSelectionContext,
    candidates: &[SkillCandidate],
    request_digest: String,
    eligible_roster_digest: String,
) -> Result<SkillSelectionDecision, SkillSelectorError> {
    let mut seen = BTreeSet::new();
    let mut resolved = Vec::new();
    let mut missing = Vec::new();
    for requested in &request.explicit_skills {
        let normalized = requested.trim().to_ascii_lowercase();
        if !seen.insert(normalized.clone()) {
            continue;
        }
        match candidates
            .iter()
            .find(|candidate| candidate.slug.eq_ignore_ascii_case(&normalized))
        {
            Some(candidate) => resolved.push(candidate.clone()),
            None => missing.push(requested.trim().to_owned()),
        }
    }
    if !missing.is_empty() {
        return Err(SkillSelectorError::InvalidInput(format!(
            "explicit skills are not promoted, trusted, and enabled: {}",
            missing.join(", ")
        )));
    }
    let evidence = resolved
        .iter()
        .map(|candidate| SkillCandidateEvidence {
            id: candidate.id,
            slug: candidate.slug.clone(),
            name: candidate.name.clone(),
            version: candidate.version.clone(),
            content_sha256: candidate.content_sha256.clone(),
            governance_class: candidate.governance_class.clone(),
            prefilter_score: 0,
            matched_terms: Vec::new(),
        })
        .collect::<Vec<_>>();
    let selected_skills = resolved
        .iter()
        .map(|candidate| ranked(candidate, 0, Vec::new(), None))
        .collect::<Vec<_>>();
    Ok(SkillSelectionDecision {
        schema: "hsm.company_skill_selection.v1",
        mode: "explicit",
        advisory_only: true,
        abstained: false,
        request_digest,
        eligible_roster_digest,
        candidate_set_digest: digest_json(&evidence)?,
        candidates: evidence,
        selected_skills: selected_skills.clone(),
        ranking: selected_skills,
        provider: None,
        model_revision: None,
        judge_choice: None,
        candidate_distribution: None,
        none_probability: None,
        input_tokens: None,
        latency_ms: None,
    })
}

fn empty_decision(
    request_digest: String,
    eligible_roster_digest: String,
) -> SkillSelectionDecision {
    SkillSelectionDecision {
        schema: "hsm.company_skill_selection.v1",
        mode: "no_eligible_skills",
        advisory_only: true,
        abstained: true,
        request_digest,
        eligible_roster_digest,
        candidate_set_digest: sha256_bytes(b"[]"),
        candidates: Vec::new(),
        selected_skills: Vec::new(),
        ranking: Vec::new(),
        provider: None,
        model_revision: None,
        judge_choice: None,
        candidate_distribution: None,
        none_probability: None,
        input_tokens: None,
        latency_ms: None,
    }
}

fn prefilter(
    request: &SkillSelectionContext,
    candidates: Vec<SkillCandidate>,
) -> Vec<ScoredCandidate> {
    let context_text = serde_json::to_string(&request.context).unwrap_or_default();
    let query_terms = terms(&format!("{} {context_text}", request.request));
    let mut scored = candidates
        .into_iter()
        .map(|candidate| {
            let slug_terms = terms(&candidate.slug);
            let name_terms = terms(&candidate.name);
            let description_terms = terms(&candidate.description);
            let body_terms = terms(&candidate.body);
            let mut score = 0;
            let mut matched_terms = Vec::new();
            for term in &query_terms {
                let mut matched = false;
                if slug_terms.contains(term) {
                    score += 12;
                    matched = true;
                }
                if name_terms.contains(term) {
                    score += 8;
                    matched = true;
                }
                if description_terms.contains(term) {
                    score += 4;
                    matched = true;
                }
                if body_terms.contains(term) {
                    score += 1;
                    matched = true;
                }
                if matched && matched_terms.len() < 24 {
                    matched_terms.push(term.clone());
                }
            }
            ScoredCandidate {
                candidate,
                score,
                matched_terms,
            }
        })
        .collect::<Vec<_>>();
    scored.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.candidate.slug.cmp(&right.candidate.slug))
            .then_with(|| left.candidate.id.cmp(&right.candidate.id))
    });
    scored.truncate(MAX_JEV_SKILLS);
    scored
}

fn terms(text: &str) -> BTreeSet<String> {
    const STOP_WORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of",
        "on", "or", "that", "the", "this", "to", "with",
    ];
    text.split(|character: char| !character.is_alphanumeric())
        .map(str::trim)
        .filter(|term| term.chars().count() > 1)
        .map(str::to_ascii_lowercase)
        .filter(|term| !STOP_WORDS.contains(&term.as_str()))
        .collect()
}

fn option_description(candidate: &SkillCandidate) -> String {
    truncate_chars(
        &format!(
            "Skill: {}\nSlug: {}\nPurpose: {}\nGovernance class: {}\nGuidance excerpt: {}",
            candidate.name,
            candidate.slug,
            candidate.description,
            candidate.governance_class,
            candidate.body
        ),
        1_950,
    )
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let mut truncated = value
        .chars()
        .take(max.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn finalize_judged(
    judged: JudgeResponse,
    scored: Vec<ScoredCandidate>,
    request_digest: String,
    eligible_roster_digest: String,
    candidate_set_digest: String,
    candidate_evidence: Vec<SkillCandidateEvidence>,
) -> Result<SkillSelectionDecision, SkillSelectorError> {
    if judged.provider != JudgeProvider::OpenJev {
        return Err(SkillSelectorError::Judge(anyhow::anyhow!(
            "skill selector requires the Open JEV provider"
        )));
    }
    let expected_ids = scored
        .iter()
        .map(|candidate| candidate.candidate.id.to_string())
        .chain(std::iter::once(NONE_OPTION.to_owned()))
        .collect::<BTreeSet<_>>();
    if judged
        .probabilities
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>()
        != expected_ids
    {
        return Err(SkillSelectorError::Judge(anyhow::anyhow!(
            "Open JEV distribution does not match the skill candidate set"
        )));
    }
    let none_probability = *judged.probabilities.get(NONE_OPTION).ok_or_else(|| {
        SkillSelectorError::Judge(anyhow::anyhow!("Open JEV omitted __none__ probability"))
    })?;
    let mut ranking = scored
        .iter()
        .map(|item| {
            let probability = judged
                .probabilities
                .get(&item.candidate.id.to_string())
                .copied();
            ranked(
                &item.candidate,
                item.score,
                item.matched_terms.clone(),
                probability,
            )
        })
        .collect::<Vec<_>>();
    ranking.sort_by(|left, right| {
        right
            .probability
            .unwrap_or_default()
            .total_cmp(&left.probability.unwrap_or_default())
            .then_with(|| left.slug.cmp(&right.slug))
    });

    let judge_choice = judged.choice.clone();
    let selected = if judged.choice == NONE_OPTION {
        None
    } else {
        ranking
            .iter()
            .find(|skill| skill.id.to_string() == judged.choice)
            .cloned()
            .filter(|skill| skill.probability.unwrap_or_default() > none_probability)
    };
    let abstained = selected.is_none();
    Ok(SkillSelectionDecision {
        schema: "hsm.company_skill_selection.v1",
        mode: "openjev",
        advisory_only: true,
        abstained,
        request_digest,
        eligible_roster_digest,
        candidate_set_digest,
        candidates: candidate_evidence,
        selected_skills: selected.into_iter().collect(),
        ranking,
        provider: Some(judged.provider),
        model_revision: Some(judged.model),
        judge_choice: Some(judge_choice),
        candidate_distribution: Some(judged.probabilities),
        none_probability: Some(none_probability),
        input_tokens: judged.input_tokens,
        latency_ms: Some(judged.latency_ms),
    })
}

fn evidence(candidate: &ScoredCandidate) -> SkillCandidateEvidence {
    SkillCandidateEvidence {
        id: candidate.candidate.id,
        slug: candidate.candidate.slug.clone(),
        name: candidate.candidate.name.clone(),
        version: candidate.candidate.version.clone(),
        content_sha256: candidate.candidate.content_sha256.clone(),
        governance_class: candidate.candidate.governance_class.clone(),
        prefilter_score: candidate.score,
        matched_terms: candidate.matched_terms.clone(),
    }
}

fn ranked(
    candidate: &SkillCandidate,
    prefilter_score: u32,
    matched_terms: Vec<String>,
    probability: Option<f64>,
) -> RankedSkill {
    RankedSkill {
        id: candidate.id,
        slug: candidate.slug.clone(),
        name: candidate.name.clone(),
        version: candidate.version.clone(),
        content_sha256: candidate.content_sha256.clone(),
        governance_class: candidate.governance_class.clone(),
        probability,
        prefilter_score,
        matched_terms,
    }
}

fn digest_candidates(candidates: &[SkillCandidate]) -> Result<String, SkillSelectorError> {
    let mut identity = candidates
        .iter()
        .map(|candidate| {
            (
                candidate.id,
                candidate.slug.as_str(),
                candidate.version.as_str(),
                candidate.content_sha256.as_str(),
            )
        })
        .collect::<Vec<_>>();
    identity.sort_by_key(|candidate| candidate.0);
    digest_json(&identity)
}

fn digest_json(value: &impl Serialize) -> Result<String, SkillSelectorError> {
    serde_json::to_vec(value)
        .map(|bytes| sha256_bytes(&bytes))
        .map_err(|error| SkillSelectorError::InvalidInput(error.to_string()))
}

fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    use super::*;

    fn candidate(index: u128, slug: &str, description: &str) -> SkillCandidate {
        SkillCandidate {
            id: Uuid::from_u128(index),
            slug: slug.into(),
            name: slug.replace('-', " "),
            description: description.into(),
            body: format!("Use {slug} for {description}"),
            version: "1.0.0".into(),
            content_sha256: format!("hash-{index}"),
            governance_class: "read_only".into(),
        }
    }

    fn context(request: &str) -> SkillSelectionContext {
        SkillSelectionContext {
            request: request.into(),
            context: json!({"phase":"implementation"}),
            explicit_skills: Vec::new(),
        }
    }

    fn response(
        choice: String,
        probabilities: BTreeMap<String, f64>,
    ) -> Result<JudgeResponse, SkillSelectorError> {
        Ok(JudgeResponse {
            confidence: probabilities[&choice],
            choice,
            probabilities,
            provider: JudgeProvider::OpenJev,
            model: "openjev-test".into(),
            input_tokens: Some(42),
            output_tokens: None,
            latency_ms: 9,
        })
    }

    #[tokio::test]
    async fn explicit_skill_resolution_bypasses_the_judge() {
        let invoked = Arc::new(AtomicBool::new(false));
        let marker = Arc::clone(&invoked);
        let mut request = context("audit this release");
        request.explicit_skills = vec!["release-audit".into()];
        let decision = recommend_with(
            request,
            vec![candidate(1, "release-audit", "release verification")],
            move |_| {
                marker.store(true, Ordering::SeqCst);
                async { unreachable!("explicit skills must bypass Open JEV") }
            },
        )
        .await
        .unwrap();

        assert!(!invoked.load(Ordering::SeqCst));
        assert_eq!(decision.mode, "explicit");
        assert_eq!(decision.selected_skills[0].slug, "release-audit");
        assert!(decision.candidate_distribution.is_none());
    }

    #[tokio::test]
    async fn lexical_prefilter_limits_openjev_to_seven_skills_plus_none() {
        let candidates = (1..=12)
            .map(|index| {
                candidate(
                    index,
                    &format!("skill-{index:02}"),
                    if index == 12 {
                        "deploy release audit"
                    } else {
                        "unrelated capability"
                    },
                )
            })
            .collect();
        let decision = recommend_with(
            context("deploy release audit"),
            candidates,
            |request| async move {
                assert_eq!(request.choices.len(), 8);
                assert!(request.choices.contains_key(NONE_OPTION));
                let selected = request
                    .choices
                    .keys()
                    .find(|choice| choice.as_str() != NONE_OPTION)
                    .unwrap()
                    .clone();
                let probabilities = request
                    .choices
                    .keys()
                    .map(|choice| (choice.clone(), if choice == &selected { 1.0 } else { 0.0 }))
                    .collect();
                response(selected, probabilities)
            },
        )
        .await
        .unwrap();

        assert_eq!(decision.candidates.len(), 7);
        assert!(decision
            .candidates
            .iter()
            .any(|item| item.slug == "skill-12"));
        assert_eq!(decision.candidate_distribution.unwrap().len(), 8);
    }

    #[tokio::test]
    async fn none_winner_causes_an_advisory_abstention() {
        let decision = recommend_with(
            context("perform an unsupported task"),
            vec![candidate(1, "release-audit", "release verification")],
            |request| async move {
                let skill_id = request
                    .choices
                    .keys()
                    .find(|choice| choice.as_str() != NONE_OPTION)
                    .unwrap()
                    .clone();
                response(
                    NONE_OPTION.into(),
                    BTreeMap::from([(NONE_OPTION.into(), 0.8), (skill_id, 0.2)]),
                )
            },
        )
        .await
        .unwrap();

        assert!(decision.abstained);
        assert!(decision.selected_skills.is_empty());
        assert_eq!(decision.none_probability, Some(0.8));
    }

    #[tokio::test]
    async fn distribution_keys_are_stable_skill_ids() {
        let first = candidate(1, "release-audit", "release verification");
        let second = candidate(2, "incident-review", "incident analysis");
        let first_id = first.id.to_string();
        let second_id = second.id.to_string();
        let decision = recommend_with(
            context("review an incident"),
            vec![first, second],
            |request| {
                let first_id = first_id.clone();
                let second_id = second_id.clone();
                async move {
                    assert!(request.choices.contains_key(&first_id));
                    assert!(request.choices.contains_key(&second_id));
                    response(
                        second_id.clone(),
                        BTreeMap::from([
                            (NONE_OPTION.into(), 0.1),
                            (first_id, 0.2),
                            (second_id, 0.7),
                        ]),
                    )
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(decision.selected_skills[0].id, Uuid::from_u128(2));
        assert_eq!(decision.selected_skills[0].probability, Some(0.7));
    }
}
