//! Typed, authenticated, shadow-only adapter for reputation-api.

use reqwest::{redirect::Policy as RedirectPolicy, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{fmt, time::Duration};
use uuid::Uuid;

const DEFAULT_URL: &str = "http://127.0.0.1:8091";
const DEFAULT_TIMEOUT_MS: u64 = 2_500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReputationSubjectKind {
    Agent,
    Tool,
    Connector,
    Domain,
}

/// Stable identity only. Titles, prompts, parameters, and other request context
/// belong in inspection/evidence metadata, never in this value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReputationSubject {
    pub kind: ReputationSubjectKind,
    pub value: String,
}

impl ReputationSubject {
    pub fn agent(company_id: Uuid, agent_id: impl AsRef<str>) -> Option<Self> {
        Some(Self {
            kind: ReputationSubjectKind::Agent,
            value: format!(
                "company:{company_id}:agent:{}",
                component(agent_id.as_ref())?
            ),
        })
    }

    pub fn tool(
        publisher: impl AsRef<str>,
        tool: impl AsRef<str>,
        version: impl AsRef<str>,
    ) -> Option<Self> {
        Some(Self {
            kind: ReputationSubjectKind::Tool,
            value: format!(
                "tool:{}:{}:{}",
                component(publisher.as_ref())?,
                component(tool.as_ref())?,
                component(version.as_ref())?
            ),
        })
    }

    pub fn connector(id: impl AsRef<str>) -> Option<Self> {
        Some(Self {
            kind: ReputationSubjectKind::Connector,
            value: format!("connector:{}", component(id.as_ref())?),
        })
    }

    pub fn domain(domain: impl AsRef<str>) -> Option<Self> {
        let normalized = domain
            .as_ref()
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if normalized.is_empty()
            || normalized.len() > 253
            || normalized.contains(|c: char| c.is_whitespace() || matches!(c, '/' | ':' | '@'))
        {
            return None;
        }
        Some(Self {
            kind: ReputationSubjectKind::Domain,
            value: format!("domain:{normalized}"),
        })
    }
}

impl fmt::Display for ReputationSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

fn component(raw: &str) -> Option<String> {
    let value = raw.trim().to_ascii_lowercase();
    if value.is_empty()
        || value.len() > 160
        || value.contains(|c: char| c.is_whitespace() || c == ':')
    {
        None
    } else {
        Some(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    ColdStart,
    ThinFile,
    Developing,
    Established,
}

impl EvidenceStatus {
    /// Database and wire contract use the same snake_case status names.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ColdStart => "cold_start",
            Self::ThinFile => "thin_file",
            Self::Developing => "developing",
            Self::Established => "established",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowRoute {
    Normal,
    Review,
    Approval,
    Block,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReputationDecisionV1 {
    pub schema: String,
    pub subject: ReputationSubject,
    pub available: bool,
    /// Native reputation-api score. Never normalize this to `0..1`.
    pub combined_score: Option<f64>,
    pub confidence: Option<f64>,
    pub evidence_status: Option<EvidenceStatus>,
    pub reason_codes: Vec<String>,
    pub model_version: Option<String>,
    pub would_route: ShadowRoute,
    pub source: String,
    pub error: Option<String>,
    pub payload: Value,
}

impl ReputationDecisionV1 {
    /// Only established, sufficiently confident positive evidence admits normal routing.
    pub fn requires_review(&self) -> bool {
        !self.available || self.would_route != ShadowRoute::Normal
    }

    pub fn unavailable(
        subject: ReputationSubject,
        source: String,
        error: impl Into<String>,
    ) -> Self {
        Self {
            schema: "company_os.reputation_decision.v1".into(),
            subject,
            available: false,
            combined_score: None,
            confidence: None,
            evidence_status: None,
            reason_codes: vec![],
            model_version: None,
            would_route: ShadowRoute::Unavailable,
            source,
            error: Some(error.into()),
            payload: json!({}),
        }
    }

    pub fn markdown_block(&self) -> String {
        format!(
            "## Reputation (shadow)\n\n- **Subject:** `{}`\n- **Raw score:** `{}`\n- **Evidence:** `{}`\n- **Would route:** `{}`\n- **Reason codes:** {}\n",
            self.subject.value.replace('`', "'"),
            self.combined_score
                .map(|score| format!("{score:.1}"))
                .unwrap_or_else(|| "unavailable".into()),
            self.evidence_status
                .map(|status| status.as_str().to_owned())
                .unwrap_or_else(|| "unavailable".into()),
            format!("{:?}", self.would_route).to_ascii_lowercase(),
            if self.reason_codes.is_empty() {
                "none".into()
            } else {
                self.reason_codes.join("; ")
            }
        )
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiResponse {
    combined_score: f64,
    confidence: f64,
    evidence_status: EvidenceStatus,
    #[serde(default)]
    reason_codes: Vec<String>,
    model_version: String,
}

pub fn enabled() -> bool {
    !matches!(
        std::env::var("HSM_REPUTATION_ENABLED")
            .unwrap_or_else(|_| "1".into())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "off" | "no"
    )
}

pub fn tool_shadow_enabled() -> bool {
    matches!(
        std::env::var("HSM_REPUTATION_TOOL_SHADOW")
            .or_else(|_| std::env::var("HSM_REPUTATION_TOOL_GATE"))
            .unwrap_or_else(|_| "1".into())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// Whether a low or unavailable tool reputation should require the existing
/// human approval path before a consequential call. Kept separate from the
/// shadow-fetch switch so operators can observe reputation without changing
/// execution authority during rollout.
pub fn reputation_tool_gate_enabled() -> bool {
    matches!(
        std::env::var("HSM_REPUTATION_TOOL_GATE")
            .unwrap_or_else(|_| "0".into())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "on" | "yes"
    )
}

fn base_url() -> String {
    std::env::var("HSM_REPUTATION_API_URL")
        .or_else(|_| std::env::var("HSM_SENTINEL_REPUTATION_URL"))
        .unwrap_or_else(|_| DEFAULT_URL.into())
        .trim_end_matches('/')
        .to_string()
}

pub fn unavailable(subject: ReputationSubject, error: impl Into<String>) -> ReputationDecisionV1 {
    ReputationDecisionV1::unavailable(subject, base_url(), error)
}

pub async fn query(subject: &ReputationSubject) -> ReputationDecisionV1 {
    let source = base_url();
    if !enabled() {
        return ReputationDecisionV1::unavailable(subject.clone(), source, "reputation disabled");
    }
    let api_key = match std::env::var("HSM_REPUTATION_API_KEY") {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            return ReputationDecisionV1::unavailable(
                subject.clone(),
                source,
                "HSM_REPUTATION_API_KEY is not configured",
            );
        }
    };
    let timeout_ms = std::env::var("HSM_REPUTATION_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(100, 30_000);
    let client = match Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .redirect(RedirectPolicy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return ReputationDecisionV1::unavailable(subject.clone(), source, error.to_string());
        }
    };
    let response = match client
        .get(format!("{source}/api/sentinel/reputation"))
        .header("x-api-key", api_key)
        .query(&[("query", subject.value.as_str())])
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return ReputationDecisionV1::unavailable(subject.clone(), source, error.to_string());
        }
    };
    let status = response.status();
    let payload = match response.json::<Value>().await {
        Ok(payload) => payload,
        Err(error) => {
            return ReputationDecisionV1::unavailable(subject.clone(), source, error.to_string());
        }
    };
    if !status.is_success() {
        let mut decision = ReputationDecisionV1::unavailable(
            subject.clone(),
            source,
            format!("reputation-api HTTP {}", status.as_u16()),
        );
        decision.payload = payload;
        return decision;
    }
    decision_from_payload(subject.clone(), source, payload)
}

fn decision_from_payload(
    subject: ReputationSubject,
    source: String,
    payload: Value,
) -> ReputationDecisionV1 {
    let parsed = match serde_json::from_value::<ApiResponse>(payload.clone()) {
        Ok(parsed) => parsed,
        Err(error) => {
            let mut decision = ReputationDecisionV1::unavailable(
                subject,
                source,
                format!("invalid ReputationDecisionV1 response: {error}"),
            );
            decision.payload = payload;
            return decision;
        }
    };
    if !(-100.0..=100.0).contains(&parsed.combined_score)
        || !(0.0..=1.0).contains(&parsed.confidence)
        || parsed.model_version.trim().is_empty()
    {
        let mut decision = ReputationDecisionV1::unavailable(
            subject,
            source,
            "reputation response contains out-of-range values",
        );
        decision.payload = payload;
        return decision;
    }
    let would_route = shadow_route(
        parsed.combined_score,
        parsed.confidence,
        parsed.evidence_status,
    );
    ReputationDecisionV1 {
        schema: "company_os.reputation_decision.v1".into(),
        subject,
        available: true,
        combined_score: Some(parsed.combined_score),
        confidence: Some(parsed.confidence),
        evidence_status: Some(parsed.evidence_status),
        reason_codes: parsed.reason_codes,
        model_version: Some(parsed.model_version),
        would_route,
        source,
        error: None,
        payload,
    }
}

pub fn shadow_route(score: f64, confidence: f64, evidence: EvidenceStatus) -> ShadowRoute {
    match evidence {
        EvidenceStatus::ColdStart | EvidenceStatus::ThinFile => ShadowRoute::Review,
        EvidenceStatus::Established if score <= -60.0 && confidence >= 0.80 => ShadowRoute::Block,
        _ if score <= -25.0 => ShadowRoute::Approval,
        EvidenceStatus::Established if score >= 20.0 && confidence >= 0.60 => ShadowRoute::Normal,
        _ => ShadowRoute::Review,
    }
}

pub async fn record_event(
    pool: Option<&PgPool>,
    company_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_ref: Option<&str>,
    event_kind: &str,
    decision: &ReputationDecisionV1,
    context: Value,
) {
    let Some(pool) = pool else { return };
    if let Err(error) = sqlx::query(
        r#"INSERT INTO company_reputation_events
           (company_id,task_id,run_id,agent_ref,subject_type,subject_ref,event_kind,
            score,verdict,source,payload,confidence,evidence_status,reason_codes,model_version,shadow_route)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(agent_ref)
    .bind(format!("{:?}", decision.subject.kind).to_ascii_lowercase())
    .bind(&decision.subject.value)
    .bind(event_kind)
    .bind(decision.combined_score)
    .bind(format!("{:?}", decision.would_route).to_ascii_lowercase())
    .bind(&decision.source)
    .bind(json!({ "context": context, "decision": decision }))
    .bind(decision.confidence)
    .bind(decision.evidence_status.map(EvidenceStatus::as_str))
    .bind(&decision.reason_codes)
    .bind(&decision.model_version)
    .bind(format!("{:?}", decision.would_route).to_ascii_lowercase())
    .execute(pool)
    .await
    {
        // Best-effort telemetry: record_event's callers (agents.rs,
        // http_tasks.rs) do not observe a Result, so a failed insert must
        // stay non-fatal, but it must not be invisible to operators.
        tracing::warn!(
            company_id = ?company_id,
            task_id = ?task_id,
            subject = %decision.subject.value,
            event_kind,
            error = %error,
            "failed to persist reputation decision event"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject() -> ReputationSubject {
        ReputationSubject::tool("hsm", "bash", "1").unwrap()
    }

    #[test]
    fn evidence_database_names_match_wire_contract() {
        for status in [
            EvidenceStatus::ColdStart,
            EvidenceStatus::ThinFile,
            EvidenceStatus::Developing,
            EvidenceStatus::Established,
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                json!(status.as_str())
            );
        }
    }

    #[test]
    fn only_normal_available_decisions_admit_without_review() {
        let mut decision = ReputationDecisionV1::unavailable(subject(), "test".into(), "offline");
        assert!(decision.requires_review());
        decision.would_route = ShadowRoute::Normal;
        assert!(
            decision.requires_review(),
            "unavailable evidence cannot admit execution"
        );
        decision.available = true;
        assert!(!decision.requires_review());
        for route in [
            ShadowRoute::Review,
            ShadowRoute::Approval,
            ShadowRoute::Block,
            ShadowRoute::Unavailable,
        ] {
            decision.would_route = route;
            assert!(decision.requires_review());
        }
    }

    #[test]
    fn parses_v1_and_preserves_raw_score() {
        let decision = decision_from_payload(
            subject(),
            "test".into(),
            json!({
                "combinedScore": -42.0,
                "confidence": 0.86,
                "evidenceStatus": "established",
                "reasonCodes": ["REPUTATION_NETWORK_EVIDENCE"],
                "modelVersion": "security-reputation-evidence-v2"
            }),
        );
        assert_eq!(decision.combined_score, Some(-42.0));
        assert_eq!(decision.confidence, Some(0.86));
        assert_eq!(decision.would_route, ShadowRoute::Approval);
    }

    #[test]
    fn evidence_decisions_control_review_admission() {
        for (score, confidence, evidence, requires_review) in [
            (100.0, 1.0, "cold_start", true),
            (100.0, 1.0, "thin_file", true),
            (25.0, 0.8, "established", false),
            (-42.0, 0.86, "established", true),
            (-80.0, 0.95, "established", true),
        ] {
            let decision = decision_from_payload(
                subject(),
                "test".into(),
                json!({
                    "combinedScore": score,
                    "confidence": confidence,
                    "evidenceStatus": evidence,
                    "modelVersion": "test-v1"
                }),
            );
            assert_eq!(
                decision.requires_review(),
                requires_review,
                "score={score}, evidence={evidence}"
            );
        }
    }

    #[test]
    fn cold_start_never_routes_normal() {
        assert_eq!(
            shadow_route(100.0, 1.0, EvidenceStatus::ColdStart),
            ShadowRoute::Review
        );
    }

    #[test]
    fn strong_negative_established_evidence_would_block() {
        assert_eq!(
            shadow_route(-80.0, 0.95, EvidenceStatus::Established),
            ShadowRoute::Block
        );
    }

    #[test]
    fn stable_subjects_reject_context() {
        assert_eq!(
            ReputationSubject::tool("HSM", "shell", "v1").unwrap().value,
            "tool:hsm:shell:v1"
        );
        assert_eq!(
            ReputationSubject::domain("Example.COM.").unwrap().value,
            "domain:example.com"
        );
        assert!(ReputationSubject::tool("hsm", "shell --arg", "v1").is_none());
    }
}
