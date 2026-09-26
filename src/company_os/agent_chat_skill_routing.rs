//! Optional governed Company Skill routing for AgentChat.
//!
//! This deep module owns mode resolution, Open JEV recommendation, prompt
//! projection, and Decision Episode evidence. AgentChat learns one interface:
//! prepare before the prompt, open after the run receipt, and settle at the
//! terminal result. A recommendation never expands tool or principal authority.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::company_skills::{
    self, selector::SkillSelectionContext, CompanySkillRecommendation, SelectedCompanySkillGuidance,
};

#[cfg(feature = "decision-calibration")]
use chrono::{DateTime, Duration, Utc};
#[cfg(feature = "decision-calibration")]
use company_os_core::decision_episode::{
    DecisionAlternative, DecisionCommand, DecisionMode, DecisionResolution, ExpectedOutcome,
    ExpectedOutcomeTarget, OpenDecision, OutcomeComparison, OutcomeDirection, OutcomeMeasure,
    OutcomeObservation, OutcomeStatus, OutcomeValue, ProvenanceClass, Recommendation,
};
#[cfg(feature = "decision-calibration")]
use company_os_core::decision_episode_store::PostgresDecisionEpisodeRepository;
#[cfg(feature = "decision-calibration")]
use sha2::{Digest, Sha256};

#[cfg(feature = "decision-calibration")]
const ROUTING_POLICY_VERSION: &str = "agent-chat-skill-routing.v1";
#[cfg(feature = "decision-calibration")]
const ROUTING_OUTCOME_METRIC: &str = "agent_chat_turn_terminal_success";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentChatSkillMode {
    #[default]
    Off,
    Recommend,
    AutoLoad,
}

impl AgentChatSkillMode {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "recommend" => Some(Self::Recommend),
            "auto_load" | "autoload" => Some(Self::AutoLoad),
            _ => None,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Recommend => "recommend",
            Self::AutoLoad => "auto_load",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AgentChatSkillRouting {
    mode: AgentChatSkillMode,
    status: &'static str,
    recommendation: Option<CompanySkillRecommendation>,
    decision_episode_id: Option<Uuid>,
    outcome_status: Option<&'static str>,
    warnings: Vec<String>,
}

impl AgentChatSkillRouting {
    fn off(warnings: Vec<String>) -> Self {
        Self {
            mode: AgentChatSkillMode::Off,
            status: "off",
            recommendation: None,
            decision_episode_id: None,
            outcome_status: None,
            warnings,
        }
    }

    pub(crate) fn prompt_markdown(&self) -> Option<String> {
        if self.mode != AgentChatSkillMode::AutoLoad {
            return None;
        }
        let selected = self.recommendation.as_ref()?.selected_guidance.as_slice();
        (!selected.is_empty()).then(|| selected_skill_markdown(selected))
    }

    pub(crate) fn response_json(&self) -> Value {
        let loaded_skills = if self.mode == AgentChatSkillMode::AutoLoad {
            self.recommendation
                .as_ref()
                .map(|recommendation| {
                    recommendation
                        .selected_guidance
                        .iter()
                        .map(|skill| {
                            json!({
                                "id": skill.id,
                                "slug": skill.slug,
                                "version": skill.version,
                                "contentSha256": skill.content_sha256,
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        json!({
            "schema": "hsm.company_os.agent_chat_skill_routing.v1",
            "mode": self.mode.as_str(),
            "status": self.status,
            "advisoryOnly": true,
            "decision": self.recommendation.as_ref().map(|value| &value.decision),
            "loadedSkills": loaded_skills,
            "decisionEpisodeId": self.decision_episode_id,
            "outcomeStatus": self.outcome_status,
            "warnings": self.warnings,
        })
    }

    pub(crate) async fn open_decision_episode(
        &mut self,
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        thread_id: Uuid,
        actor: &str,
        governance: &Value,
    ) {
        #[cfg(feature = "decision-calibration")]
        let Some(recommendation) = self.recommendation.as_ref() else {
            return;
        };
        #[cfg(feature = "decision-calibration")]
        {
            let now = Utc::now();
            let Some(plan) = build_episode_plan(
                recommendation,
                self.mode,
                company_id,
                run_id,
                thread_id,
                actor,
                now,
            ) else {
                return;
            };
            let mut tx = match pool.begin().await {
                Ok(tx) => tx,
                Err(error) => {
                    self.warnings
                        .push(format!("decision episode transaction failed: {error}"));
                    return;
                }
            };
            let created = match PostgresDecisionEpisodeRepository::create_tx(
                &mut tx,
                &plan.decision_key,
                plan.open,
            )
            .await
            {
                Ok(created) => created,
                Err(error) => {
                    let _ = tx.rollback().await;
                    self.warnings
                        .push(format!("decision episode create failed: {error:?}"));
                    return;
                }
            };
            let episode_id = created.snapshot.episode_id;
            if let Err(error) = PostgresDecisionEpisodeRepository::append_tx(
                &mut tx,
                company_id,
                episode_id,
                plan.recommendation,
            )
            .await
            {
                let _ = tx.rollback().await;
                self.warnings
                    .push(format!("decision recommendation failed: {error:?}"));
                return;
            }
            let resolved = match PostgresDecisionEpisodeRepository::append_tx(
                &mut tx,
                company_id,
                episode_id,
                plan.resolution,
            )
            .await
            {
                Ok(resolved) => resolved,
                Err(error) => {
                    let _ = tx.rollback().await;
                    self.warnings
                        .push(format!("decision resolution failed: {error:?}"));
                    return;
                }
            };
            if let Err((_, body)) = super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                actor,
                "agent_chat_skill_routing_recorded",
                "decision_episode",
                &episode_id.to_string(),
                json!({
                    "schema":"hsm.company_os.agent_chat_skill_routing_recorded.v1",
                    "runId":run_id,
                    "threadId":thread_id,
                    "mode":self.mode,
                    "decisionKey":resolved.decision_key,
                    "sequence":resolved.head.sequence,
                    "advisoryOnly":true,
                }),
                governance,
            )
            .await
            {
                let _ = tx.rollback().await;
                self.warnings
                    .push(format!("decision receipt failed: {}", body.0));
                return;
            }
            match tx.commit().await {
                Ok(()) => self.decision_episode_id = Some(episode_id),
                Err(error) => self
                    .warnings
                    .push(format!("decision episode commit failed: {error}")),
            }
        }
        #[cfg(not(feature = "decision-calibration"))]
        {
            let _ = (pool, company_id, run_id, thread_id, actor, governance);
            // Mirror the feature-enabled branch's early return: a turn with
            // no recommendation (mode Off, or selection failed) never had a
            // Decision Episode to open, feature or no feature, so it must
            // not be reported as "unavailable".
            if self.recommendation.is_none() {
                return;
            }
            self.warnings.push(
                "Decision Episode recording is unavailable without the decision-calibration feature"
                    .into(),
            );
        }
    }

    pub(crate) async fn record_terminal_outcome(
        &mut self,
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        actor: &str,
        governance: &Value,
        succeeded: bool,
    ) {
        #[cfg(feature = "decision-calibration")]
        let Some(episode_id) = self.decision_episode_id
        else {
            return;
        };
        #[cfg(feature = "decision-calibration")]
        {
            let now = Utc::now();
            let observation = terminal_outcome(run_id, succeeded, now);
            let mut tx = match pool.begin().await {
                Ok(tx) => tx,
                Err(error) => {
                    self.warnings
                        .push(format!("skill-routing outcome transaction failed: {error}"));
                    self.outcome_status = Some("recording_failed");
                    return;
                }
            };
            let stored = match PostgresDecisionEpisodeRepository::append_tx(
                &mut tx,
                company_id,
                episode_id,
                DecisionCommand::ObserveOutcome(observation.clone()),
            )
            .await
            {
                Ok(stored) => stored,
                Err(error) => {
                    let _ = tx.rollback().await;
                    self.outcome_status = Some("recording_failed");
                    self.warnings
                        .push(format!("skill-routing outcome failed: {error:?}"));
                    return;
                }
            };
            if let Err((_, body)) = super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                actor,
                "agent_chat_skill_routing_outcome_recorded",
                "decision_episode",
                &episode_id.to_string(),
                json!({
                    "schema":"hsm.company_os.agent_chat_skill_routing_outcome.v1",
                    "runId":run_id,
                    "succeeded":succeeded,
                    "status":observation.status,
                    "sequence":stored.head.sequence,
                    "causalSkillValueEstablished":false,
                }),
                governance,
            )
            .await
            {
                let _ = tx.rollback().await;
                self.outcome_status = Some("recording_failed");
                self.warnings
                    .push(format!("skill-routing outcome receipt failed: {}", body.0));
                return;
            }
            match tx.commit().await {
                Ok(()) => self.outcome_status = Some("recorded"),
                Err(error) => {
                    self.outcome_status = Some("recording_failed");
                    self.warnings
                        .push(format!("skill-routing outcome commit failed: {error}"));
                }
            }
        }
        #[cfg(not(feature = "decision-calibration"))]
        {
            let _ = (pool, company_id, run_id, actor, governance, succeeded);
            // Same guard as open_decision_episode: a turn that never had a
            // recommendation never had routing to report an outcome for.
            if self.recommendation.is_none() {
                return;
            }
            self.outcome_status = Some("feature_disabled");
        }
    }
}

/// Resolve the optional mode and call the governed Company Skill selector.
/// Any provider/storage failure degrades to normal AgentChat behavior.
pub(crate) async fn prepare(
    pool: &PgPool,
    company_id: Uuid,
    message: &str,
    history: &[(String, String)],
    request_mode: Option<AgentChatSkillMode>,
    explicit_skills: Vec<String>,
) -> AgentChatSkillRouting {
    let (mode, mut warnings) = resolve_mode(pool, company_id, request_mode).await;
    if mode == AgentChatSkillMode::Off {
        return AgentChatSkillRouting::off(warnings);
    }
    let context = json!({
        "surface":"agent_chat",
        "history": history.iter().rev().take(6).rev().map(|(role, content)| {
            json!({"role":role,"content":truncate_chars(content, 1200)})
        }).collect::<Vec<_>>(),
    });
    match company_skills::recommend_for_company(
        pool,
        company_id,
        SkillSelectionContext {
            request: message.to_owned(),
            context,
            explicit_skills,
        },
    )
    .await
    {
        Ok(recommendation) => {
            let status = if recommendation.decision.abstained {
                "abstained"
            } else if mode == AgentChatSkillMode::AutoLoad {
                "loaded"
            } else {
                "recommended"
            };
            AgentChatSkillRouting {
                mode,
                status,
                recommendation: Some(recommendation),
                decision_episode_id: None,
                outcome_status: None,
                warnings,
            }
        }
        Err(error) => {
            warnings.push(error.to_string());
            AgentChatSkillRouting {
                mode,
                status: "selection_failed",
                recommendation: None,
                decision_episode_id: None,
                outcome_status: None,
                warnings,
            }
        }
    }
}

async fn resolve_mode(
    pool: &PgPool,
    company_id: Uuid,
    request_mode: Option<AgentChatSkillMode>,
) -> (AgentChatSkillMode, Vec<String>) {
    if let Some(mode) = request_mode {
        return (mode, Vec::new());
    }
    let mut warnings = Vec::new();
    match sqlx::query_scalar::<_, Option<String>>(
        "SELECT metadata->>'agent_chat_skill_selection_mode' FROM companies WHERE id=$1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(Some(value))) => match AgentChatSkillMode::parse(&value) {
            Some(mode) => return (mode, warnings),
            None => warnings.push(format!(
                "invalid company agent_chat_skill_selection_mode {value:?}; using fallback"
            )),
        },
        Ok(_) => {}
        Err(error) => warnings.push(format!(
            "company skill-selection mode lookup failed; using fallback: {error}"
        )),
    }
    if let Ok(value) = std::env::var("HSM_AGENT_CHAT_SKILL_SELECTION_MODE") {
        match AgentChatSkillMode::parse(&value) {
            Some(mode) => return (mode, warnings),
            None => warnings.push(format!(
                "invalid HSM_AGENT_CHAT_SKILL_SELECTION_MODE {value:?}; using recommend"
            )),
        }
    }
    // Recommendation is the safe product default: it is advisory and does
    // not add prompt guidance, tools, permissions, or approvals. Operators
    // must explicitly choose auto_load for one-turn guidance projection.
    (AgentChatSkillMode::Recommend, warnings)
}

fn selected_skill_markdown(skills: &[SelectedCompanySkillGuidance]) -> String {
    let mut out = String::from(
        "## Governed Company Skill guidance\n\nThe following promoted, trusted, enabled Company Skill was selected for this turn. It is guidance only and does not grant tools, permissions, approval, or execution authority.\n\n",
    );
    for skill in skills {
        out.push_str(&format!(
            "### {} (`{}`)\n\n- Version: `{}`\n- Content SHA-256: `{}`\n- Governance class: `{}`\n\n<company-skill-guidance>\n{}\n</company-skill-guidance>\n\n",
            skill.name,
            skill.slug,
            skill.version,
            skill.content_sha256,
            skill.governance_class,
            skill.body.trim(),
        ));
    }
    out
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

#[cfg(feature = "decision-calibration")]
struct EpisodePlan {
    decision_key: String,
    open: OpenDecision,
    recommendation: DecisionCommand,
    resolution: DecisionCommand,
}

#[cfg(feature = "decision-calibration")]
fn build_episode_plan(
    recommendation: &CompanySkillRecommendation,
    mode: AgentChatSkillMode,
    company_id: Uuid,
    run_id: Uuid,
    thread_id: Uuid,
    actor: &str,
    now: DateTime<Utc>,
) -> Option<EpisodePlan> {
    let decision = &recommendation.decision;
    if decision.candidates.is_empty() {
        return None;
    }
    // Record what was actually selected (and so recommended/loaded), not the
    // judge's raw pick: in openjev mode the judge can choose a skill that
    // then fails the none_probability filter, leaving `selected_skills`
    // empty (abstained) while `judge_choice` still names that skill. Keying
    // the episode on `judge_choice` in that case would attribute a
    // resolution to a skill that was never recommended or loaded.
    let option_key = decision
        .selected_skills
        .first()
        .map(|skill| skill.id.to_string())
        .unwrap_or_else(|| "__none__".into());
    let confidence = decision
        .candidate_distribution
        .as_ref()
        .and_then(|distribution| distribution.get(&option_key))
        .copied()
        .or(decision.none_probability)
        .unwrap_or(1.0);
    let mut alternatives = decision
        .candidates
        .iter()
        .map(|candidate| DecisionAlternative {
            key: candidate.id.to_string(),
            label: candidate.slug.clone(),
        })
        .collect::<Vec<_>>();
    alternatives.push(DecisionAlternative {
        key: "__none__".into(),
        label: "No eligible skill fits".into(),
    });
    let policy_digest = digest_json(&json!({
        "policy":ROUTING_POLICY_VERSION,
        "mode":mode,
        "eligibleRosterDigest":decision.eligible_roster_digest,
        "candidateSetDigest":decision.candidate_set_digest,
    }));
    let open = OpenDecision {
        episode_id: Uuid::new_v4(),
        company_id,
        task_id: None,
        goal_id: None,
        dri_ref: actor.to_owned(),
        opened_by: actor.to_owned(),
        question: format!(
            "Which governed Company Skill should AgentChat {} for this turn?",
            if mode == AgentChatSkillMode::AutoLoad {
                "load"
            } else {
                "recommend"
            }
        ),
        objective: "Improve AgentChat task fit without expanding execution authority".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: ROUTING_OUTCOME_METRIC.into(),
            direction: OutcomeDirection::AtLeast,
            target: Some(ExpectedOutcomeTarget {
                canonical_value: "1".into(),
                unit: "boolean".into(),
                currency: None,
            }),
            evaluation_note: "Terminal completion is operational evidence only; it does not establish response quality or causal skill usefulness.".into(),
        }],
        alternatives,
        context_digest: decision.request_digest.clone(),
        policy_version: ROUTING_POLICY_VERSION.into(),
        policy_digest,
        outcome_horizon_at: now + Duration::milliseconds(1),
        opened_at: now,
    };
    let evidence_refs = vec![
        format!("agent_chat_run:{run_id}"),
        format!("agent_chat_thread:{thread_id}"),
        format!("skill_candidate_set:{}", decision.candidate_set_digest),
        format!(
            "judge:{}:{}",
            decision
                .provider
                .map(|provider| provider.label())
                .unwrap_or("deterministic"),
            decision.model_revision.as_deref().unwrap_or("none")
        ),
    ];
    Some(EpisodePlan {
        decision_key: format!("agent-chat-skill-routing:{run_id}"),
        recommendation: DecisionCommand::RecordRecommendation(Recommendation {
            option_key: option_key.clone(),
            rationale: format!(
                "{} selected from the sealed eligible Company Skill candidate set",
                decision.mode
            ),
            confidence,
            evidence_refs,
            recommended_at: now,
        }),
        resolution: DecisionCommand::Resolve(DecisionResolution {
            option_key,
            mode: DecisionMode::Automated,
            decided_by: "company_os.agent_chat_skill_routing".into(),
            authority_ref: format!("agent_chat_run:{run_id}"),
            decided_at: now,
        }),
        open,
    })
}

#[cfg(feature = "decision-calibration")]
fn terminal_outcome(run_id: Uuid, succeeded: bool, now: DateTime<Utc>) -> OutcomeObservation {
    OutcomeObservation {
        observation_id: Uuid::new_v4(),
        // The terminal transport status is known now, but a single chat turn
        // is not a mature quality or causal outcome. A later verifier may add
        // mature evidence at the episode's declared horizon.
        status: OutcomeStatus::Preliminary,
        summary: if succeeded {
            "AgentChat reached terminal success. This does not by itself prove the selected skill improved response quality."
        } else {
            "AgentChat reached terminal error. This does not isolate the selected skill as the cause."
        }
        .into(),
        measures: vec![OutcomeMeasure {
            metric: ROUTING_OUTCOME_METRIC.into(),
            value: OutcomeValue::Known {
                canonical_value: if succeeded { "1" } else { "0" }.into(),
                unit: "boolean".into(),
                currency: None,
                provenance: ProvenanceClass::Derived,
            },
        }],
        comparison: OutcomeComparison::NotEstablished,
        evidence_refs: vec![format!("agent_chat_run:{run_id}")],
        observed_at: now,
        as_of: now,
    }
}

#[cfg(feature = "decision-calibration")]
fn digest_json(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).expect("bounded routing policy serializes");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::llm::JudgeProvider;

    use super::*;
    use crate::company_os::company_skills::selector::{
        RankedSkill, SkillCandidateEvidence, SkillSelectionDecision,
    };

    fn recommendation() -> CompanySkillRecommendation {
        let id = Uuid::from_u128(7);
        CompanySkillRecommendation {
            decision: SkillSelectionDecision {
                schema: "hsm.company_skill_selection.v1",
                mode: "openjev",
                advisory_only: true,
                abstained: false,
                request_digest: format!("sha256:{}", "1".repeat(64)),
                eligible_roster_digest: format!("sha256:{}", "2".repeat(64)),
                candidate_set_digest: format!("sha256:{}", "3".repeat(64)),
                candidates: vec![SkillCandidateEvidence {
                    id,
                    slug: "release-audit".into(),
                    name: "Release audit".into(),
                    version: "1.0.0".into(),
                    content_sha256: "content".into(),
                    governance_class: "read_only".into(),
                    prefilter_score: 12,
                    matched_terms: vec!["release".into()],
                }],
                selected_skills: vec![RankedSkill {
                    id,
                    slug: "release-audit".into(),
                    name: "Release audit".into(),
                    version: "1.0.0".into(),
                    content_sha256: "content".into(),
                    governance_class: "read_only".into(),
                    probability: Some(0.8),
                    prefilter_score: 12,
                    matched_terms: vec!["release".into()],
                }],
                ranking: Vec::new(),
                provider: Some(JudgeProvider::OpenJev),
                model_revision: Some("model".into()),
                judge_choice: Some(id.to_string()),
                candidate_distribution: Some(BTreeMap::from([
                    (id.to_string(), 0.8),
                    ("__none__".into(), 0.2),
                ])),
                none_probability: Some(0.2),
                input_tokens: Some(10),
                latency_ms: Some(5),
            },
            selected_guidance: vec![SelectedCompanySkillGuidance {
                id,
                slug: "release-audit".into(),
                name: "Release audit".into(),
                version: "1.0.0".into(),
                content_sha256: "content".into(),
                governance_class: "read_only".into(),
                body: "Verify tests and rollback readiness.".into(),
            }],
        }
    }

    #[test]
    fn only_auto_load_projects_selected_skill_guidance_into_the_prompt() {
        let mut routing = AgentChatSkillRouting {
            mode: AgentChatSkillMode::Recommend,
            status: "recommended",
            recommendation: Some(recommendation()),
            decision_episode_id: None,
            outcome_status: None,
            warnings: Vec::new(),
        };
        assert!(routing.prompt_markdown().is_none());
        routing.mode = AgentChatSkillMode::AutoLoad;
        let prompt = routing.prompt_markdown().expect("auto-loaded guidance");
        assert!(prompt.contains("Verify tests and rollback readiness."));
        assert!(prompt.contains("does not grant tools, permissions, approval"));
    }

    #[test]
    fn mode_parser_is_closed() {
        assert_eq!(
            AgentChatSkillMode::parse("off"),
            Some(AgentChatSkillMode::Off)
        );
        assert_eq!(
            AgentChatSkillMode::parse("recommend"),
            Some(AgentChatSkillMode::Recommend)
        );
        assert_eq!(
            AgentChatSkillMode::parse("auto_load"),
            Some(AgentChatSkillMode::AutoLoad)
        );
        assert_eq!(AgentChatSkillMode::parse("always_execute"), None);
        assert_eq!(AgentChatSkillMode::default(), AgentChatSkillMode::Off);
    }

    #[cfg(feature = "decision-calibration")]
    #[test]
    fn decision_episode_plan_is_advisory_and_replayable() {
        let now = Utc::now();
        let run_id = Uuid::from_u128(10);
        let plan = build_episode_plan(
            &recommendation(),
            AgentChatSkillMode::AutoLoad,
            Uuid::from_u128(11),
            run_id,
            Uuid::from_u128(12),
            "operator",
            now,
        )
        .expect("episode plan");
        let episode = company_os_core::decision_episode::DecisionEpisode::open(plan.open)
            .expect("valid open decision");
        let (episode, _) = episode
            .handle(plan.recommendation)
            .expect("recommendation accepted");
        let (episode, _) = episode
            .handle(plan.resolution)
            .expect("resolution accepted");
        assert!(!episode.snapshot().has_execution_authority);
    }
}
