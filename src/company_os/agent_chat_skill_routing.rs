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
const ROUTING_POLICY_VERSION: &str = "agent-chat-skill-routing.v2";
#[cfg(feature = "decision-calibration")]
const ROUTING_OUTCOME_METRIC: &str = "agent_chat_turn_terminal_success";

// OpenJEV's values are conditional probability mass over this sealed candidate
// set, not calibrated estimates that a skill will succeed in the real world.
// These deterministic gates decide whether AgentChat may project advisory
// guidance into one prompt; they do not change the underlying recommendation.
const AUTO_LOAD_POLICY_VERSION: &str = "agent-chat-skill-autoload-admission.v1";
const AUTO_LOAD_MINIMUM_SELECTED_PROBABILITY_MASS: f64 = 0.45;
const AUTO_LOAD_MINIMUM_NONE_MARGIN: f64 = 0.20;
const AUTO_LOAD_MINIMUM_RUNNER_UP_MARGIN: f64 = 0.30;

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
    auto_load_admission: Option<AutoLoadAdmission>,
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
            auto_load_admission: None,
            decision_episode_id: None,
            outcome_status: None,
            warnings,
        }
    }

    pub(crate) fn prompt_markdown(&self) -> Option<String> {
        if self.mode != AgentChatSkillMode::AutoLoad
            || !self
                .auto_load_admission
                .as_ref()
                .is_some_and(|admission| admission.accepted)
        {
            return None;
        }
        let selected = self.recommendation.as_ref()?.selected_guidance.as_slice();
        (!selected.is_empty()).then(|| selected_skill_markdown(selected))
    }

    pub(crate) fn response_json(&self) -> Value {
        let loaded_skills = if self
            .auto_load_admission
            .as_ref()
            .is_some_and(|admission| admission.accepted)
        {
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
            "autoLoadAdmission": self.auto_load_admission,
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
                self.auto_load_admission.as_ref(),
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
            let auto_load_admission = (mode == AgentChatSkillMode::AutoLoad)
                .then(|| evaluate_auto_load_admission(&recommendation));
            let status = if recommendation.decision.abstained {
                "abstained"
            } else if auto_load_admission
                .as_ref()
                .is_some_and(|admission| admission.accepted)
            {
                "loaded"
            } else {
                "recommended"
            };
            AgentChatSkillRouting {
                mode,
                status,
                recommendation: Some(recommendation),
                auto_load_admission,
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
                auto_load_admission: None,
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

/// The one-turn prompt-projection policy for a selected Company Skill.
///
/// `selected_probability_mass` and the margins are deliberately named after
/// the bounded OpenJEV distribution. They are not calibrated confidence or a
/// prediction of a successful business outcome.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AutoLoadAdmission {
    accepted: bool,
    policy_version: &'static str,
    probability_semantics: &'static str,
    basis: &'static str,
    reason: &'static str,
    selected_probability_mass: Option<f64>,
    none_probability_mass: Option<f64>,
    runner_up_probability_mass: Option<f64>,
    none_margin: Option<f64>,
    runner_up_margin: Option<f64>,
    minimum_selected_probability_mass: f64,
    minimum_none_margin: f64,
    minimum_runner_up_margin: f64,
}

impl AutoLoadAdmission {
    fn reject(basis: &'static str, reason: &'static str) -> Self {
        Self {
            accepted: false,
            policy_version: AUTO_LOAD_POLICY_VERSION,
            probability_semantics: "conditional_candidate_probability_mass_uncalibrated",
            basis,
            reason,
            selected_probability_mass: None,
            none_probability_mass: None,
            runner_up_probability_mass: None,
            none_margin: None,
            runner_up_margin: None,
            minimum_selected_probability_mass: AUTO_LOAD_MINIMUM_SELECTED_PROBABILITY_MASS,
            minimum_none_margin: AUTO_LOAD_MINIMUM_NONE_MARGIN,
            minimum_runner_up_margin: AUTO_LOAD_MINIMUM_RUNNER_UP_MARGIN,
        }
    }

    fn with_probability_mass(
        mut self,
        selected_probability_mass: f64,
        none_probability_mass: f64,
        runner_up_probability_mass: f64,
    ) -> Self {
        self.selected_probability_mass = Some(selected_probability_mass);
        self.none_probability_mass = Some(none_probability_mass);
        self.runner_up_probability_mass = Some(runner_up_probability_mass);
        self.none_margin = Some(selected_probability_mass - none_probability_mass);
        self.runner_up_margin = Some(selected_probability_mass - runner_up_probability_mass);
        self
    }
}

fn evaluate_auto_load_admission(recommendation: &CompanySkillRecommendation) -> AutoLoadAdmission {
    let decision = &recommendation.decision;
    if decision.abstained || recommendation.selected_guidance.is_empty() {
        return AutoLoadAdmission::reject("no_selected_skill", "no_selected_guidance");
    }
    // A caller that names an eligible Company Skill has already made the
    // selection deterministically. This is not an interpretation of an
    // OpenJEV distribution and remains limited to prompt guidance.
    if decision.mode == "explicit" {
        let mut admission = AutoLoadAdmission::reject("explicit_skill", "explicit_skill_requested");
        admission.accepted = true;
        return admission;
    }
    if decision.mode != "openjev" {
        return AutoLoadAdmission::reject(
            "unsupported_selection_mode",
            "selection_mode_has_no_autoload_admission_policy",
        );
    }

    let Some(selected) = decision.selected_skills.first() else {
        return AutoLoadAdmission::reject("openjev_distribution", "no_selected_skill");
    };
    let Some(distribution) = decision.candidate_distribution.as_ref() else {
        return AutoLoadAdmission::reject(
            "openjev_distribution",
            "missing_probability_distribution",
        );
    };
    let selected_key = selected.id.to_string();
    let Some(selected_probability_mass) = distribution.get(&selected_key).copied() else {
        return AutoLoadAdmission::reject(
            "openjev_distribution",
            "missing_selected_probability_mass",
        );
    };
    let Some(none_probability_mass) = distribution.get("__none__").copied() else {
        return AutoLoadAdmission::reject("openjev_distribution", "missing_none_probability_mass");
    };
    let runner_up_probability_mass = distribution
        .iter()
        .filter(|(key, _)| key.as_str() != "__none__" && key.as_str() != selected_key.as_str())
        .map(|(_, probability)| *probability)
        .fold(0.0_f64, f64::max);
    if ![
        selected_probability_mass,
        none_probability_mass,
        runner_up_probability_mass,
    ]
    .into_iter()
    .all(|value| value.is_finite() && (0.0..=1.0).contains(&value))
    {
        return AutoLoadAdmission::reject(
            "openjev_distribution",
            "invalid_probability_distribution",
        );
    }

    let admission = AutoLoadAdmission::reject("openjev_distribution", "accepted")
        .with_probability_mass(
            selected_probability_mass,
            none_probability_mass,
            runner_up_probability_mass,
        );
    if selected_probability_mass < AUTO_LOAD_MINIMUM_SELECTED_PROBABILITY_MASS {
        return AutoLoadAdmission {
            reason: "selected_probability_mass_below_minimum",
            ..admission
        };
    }
    if admission.none_margin.expect("mass is populated") < AUTO_LOAD_MINIMUM_NONE_MARGIN {
        return AutoLoadAdmission {
            reason: "none_margin_below_minimum",
            ..admission
        };
    }
    if admission.runner_up_margin.expect("mass is populated") < AUTO_LOAD_MINIMUM_RUNNER_UP_MARGIN {
        return AutoLoadAdmission {
            reason: "runner_up_margin_below_minimum",
            ..admission
        };
    }
    AutoLoadAdmission {
        accepted: true,
        reason: "bounded_distribution_clears_admission_thresholds",
        ..admission
    }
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
    auto_load_admission: Option<&AutoLoadAdmission>,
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
    // The Decision Episode schema calls this field `confidence`; for OpenJEV
    // it stores only conditional candidate probability mass. The rationale and
    // admission evidence below make that non-calibration contract explicit.
    let conditional_probability_mass = decision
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
        "autoLoadAdmission":auto_load_admission,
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
        auto_load_admission_evidence_ref(auto_load_admission),
    ];
    Some(EpisodePlan {
        decision_key: format!("agent-chat-skill-routing:{run_id}"),
        recommendation: DecisionCommand::RecordRecommendation(Recommendation {
            option_key: option_key.clone(),
            rationale: format!(
                "{} selected from the sealed eligible Company Skill candidate set; {}",
                decision.mode,
                auto_load_admission_rationale(auto_load_admission),
            ),
            confidence: conditional_probability_mass,
            evidence_refs,
            recommended_at: now,
            model_provenance: None,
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
fn auto_load_admission_rationale(admission: Option<&AutoLoadAdmission>) -> String {
    let Some(admission) = admission else {
        return "auto-load was not requested".into();
    };
    format!(
        "auto-load admission {} under {} ({}, {}); OpenJEV values are conditional, uncalibrated candidate probability mass: selected={:?}, none={:?}, runner_up={:?}, none_margin={:?}, runner_up_margin={:?}",
        if admission.accepted {
            "accepted"
        } else {
            "rejected"
        },
        admission.policy_version,
        admission.basis,
        admission.reason,
        admission.selected_probability_mass,
        admission.none_probability_mass,
        admission.runner_up_probability_mass,
        admission.none_margin,
        admission.runner_up_margin,
    )
}

#[cfg(feature = "decision-calibration")]
fn auto_load_admission_evidence_ref(admission: Option<&AutoLoadAdmission>) -> String {
    let Some(admission) = admission else {
        return "auto_load_admission:not_requested".into();
    };
    format!(
        "auto_load_admission:policy={};accepted={};basis={};reason={};selected_probability_mass={:?};none_probability_mass={:?};runner_up_probability_mass={:?};none_margin={:?};runner_up_margin={:?}",
        admission.policy_version,
        admission.accepted,
        admission.basis,
        admission.reason,
        admission.selected_probability_mass,
        admission.none_probability_mass,
        admission.runner_up_probability_mass,
        admission.none_margin,
        admission.runner_up_margin,
    )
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

    fn recommendation_with_distribution(
        selected_probability_mass: f64,
        none_probability_mass: f64,
        runner_up_probability_mass: Option<f64>,
    ) -> CompanySkillRecommendation {
        let mut value = recommendation();
        let selected_id = value.decision.selected_skills[0].id;
        value.decision.selected_skills[0].probability = Some(selected_probability_mass);
        value.decision.none_probability = Some(none_probability_mass);
        let mut distribution = BTreeMap::from([
            (selected_id.to_string(), selected_probability_mass),
            ("__none__".into(), none_probability_mass),
        ]);
        if let Some(runner_up_probability_mass) = runner_up_probability_mass {
            let runner_up_id = Uuid::from_u128(8);
            distribution.insert(runner_up_id.to_string(), runner_up_probability_mass);
            value.decision.candidates.push(SkillCandidateEvidence {
                id: runner_up_id,
                slug: "deployment-checklist".into(),
                name: "Deployment checklist".into(),
                version: "1.0.0".into(),
                content_sha256: "runner-up-content".into(),
                governance_class: "read_only".into(),
                prefilter_score: 11,
                matched_terms: vec!["release".into()],
            });
        }
        value.decision.candidate_distribution = Some(distribution);
        value
    }

    fn routing_for(
        mode: AgentChatSkillMode,
        recommendation: CompanySkillRecommendation,
    ) -> AgentChatSkillRouting {
        let auto_load_admission = (mode == AgentChatSkillMode::AutoLoad)
            .then(|| evaluate_auto_load_admission(&recommendation));
        let status = if recommendation.decision.abstained {
            "abstained"
        } else if auto_load_admission
            .as_ref()
            .is_some_and(|admission| admission.accepted)
        {
            "loaded"
        } else {
            "recommended"
        };
        AgentChatSkillRouting {
            mode,
            status,
            recommendation: Some(recommendation),
            auto_load_admission,
            decision_episode_id: None,
            outcome_status: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn auto_load_projects_guidance_only_after_openjev_clears_the_gate() {
        let routing = routing_for(AgentChatSkillMode::AutoLoad, recommendation());
        assert_eq!(routing.status, "loaded");
        let prompt = routing.prompt_markdown().expect("auto-loaded guidance");
        assert!(prompt.contains("Verify tests and rollback readiness."));
        assert!(prompt.contains("does not grant tools, permissions, approval"));
        assert_eq!(
            routing.response_json()["autoLoadAdmission"]["accepted"],
            true
        );
        assert_eq!(
            routing.response_json()["autoLoadAdmission"]["probabilitySemantics"],
            "conditional_candidate_probability_mass_uncalibrated"
        );
    }

    #[test]
    fn close_openjev_score_against_none_keeps_auto_load_advisory() {
        let routing = routing_for(
            AgentChatSkillMode::AutoLoad,
            recommendation_with_distribution(0.55, 0.45, None),
        );

        assert_eq!(routing.status, "recommended");
        assert!(routing.prompt_markdown().is_none());
        assert!(routing.response_json()["loadedSkills"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            routing.response_json()["autoLoadAdmission"]["reason"],
            "none_margin_below_minimum"
        );
    }

    #[test]
    fn close_openjev_score_against_runner_up_keeps_auto_load_advisory() {
        let routing = routing_for(
            AgentChatSkillMode::AutoLoad,
            recommendation_with_distribution(0.62, 0.05, Some(0.33)),
        );

        assert_eq!(routing.status, "recommended");
        assert!(routing.prompt_markdown().is_none());
        assert_eq!(
            routing.response_json()["autoLoadAdmission"]["reason"],
            "runner_up_margin_below_minimum"
        );
    }

    #[test]
    fn recommend_never_projects_skill_guidance_even_for_a_strong_selection() {
        let routing = routing_for(AgentChatSkillMode::Recommend, recommendation());

        assert_eq!(routing.status, "recommended");
        assert!(routing.prompt_markdown().is_none());
        assert!(routing.response_json()["autoLoadAdmission"].is_null());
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
        let recommendation = recommendation();
        let admission = evaluate_auto_load_admission(&recommendation);
        let plan = build_episode_plan(
            &recommendation,
            AgentChatSkillMode::AutoLoad,
            Some(&admission),
            Uuid::from_u128(11),
            run_id,
            Uuid::from_u128(12),
            "operator",
            now,
        )
        .expect("episode plan");
        let DecisionCommand::RecordRecommendation(recorded_recommendation) = &plan.recommendation
        else {
            panic!("episode plan should record the routing recommendation");
        };
        assert!(recorded_recommendation
            .rationale
            .contains("conditional, uncalibrated candidate probability mass"));
        assert!(recorded_recommendation
            .evidence_refs
            .iter()
            .any(|reference| reference.contains(AUTO_LOAD_POLICY_VERSION)));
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
