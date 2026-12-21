//! Company OS reputation adapter.
//!
//! This intentionally treats the external reputation-api as advisory evidence:
//! successful low-trust observations can raise approval requirements, while
//! outages are recorded as unavailable and do not block normal work.

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

const DEFAULT_REPUTATION_URL: &str = "http://127.0.0.1:8091";
const DEFAULT_TIMEOUT_MS: u64 = 2_500;
const DEFAULT_LOW_THRESHOLD: f64 = 0.40;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReputationObservation {
    pub query: String,
    pub available: bool,
    pub score: Option<f64>,
    pub verdict: Option<String>,
    pub reasons: Vec<String>,
    pub low_reputation: bool,
    pub source: String,
    pub error: Option<String>,
    pub payload: Value,
}

impl ReputationObservation {
    pub fn unavailable(query: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            available: false,
            score: None,
            verdict: Some("unavailable".to_string()),
            reasons: vec![],
            low_reputation: false,
            source: reputation_base_url(),
            error: Some(error.into()),
            payload: json!({}),
        }
    }

    pub fn markdown_block(&self) -> String {
        let score = self
            .score
            .map(|s| format!("{s:.2}"))
            .unwrap_or_else(|| "unavailable".to_string());
        let verdict = self.verdict.as_deref().unwrap_or("unknown");
        let gate = if self.low_reputation {
            "approval_required"
        } else if self.available {
            "normal"
        } else {
            "fail_open"
        };
        let reasons = if self.reasons.is_empty() {
            "none".to_string()
        } else {
            self.reasons.join("; ")
        };
        format!(
            "## Reputation score\n\n- **Query:** `{}`\n- **Score:** `{}`\n- **Verdict:** `{}`\n- **Gate:** `{}`\n- **Reasons:** {}\n",
            self.query.replace('`', "'"),
            score,
            verdict.replace('`', "'"),
            gate,
            reasons
        )
    }
}

pub fn reputation_base_url() -> String {
    std::env::var("HSM_REPUTATION_API_URL")
        .or_else(|_| std::env::var("HSM_SENTINEL_REPUTATION_URL"))
        .unwrap_or_else(|_| DEFAULT_REPUTATION_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

pub fn reputation_low_threshold() -> f64 {
    std::env::var("HSM_REPUTATION_LOW_THRESHOLD")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| (0.0..=1.0).contains(v))
        .unwrap_or(DEFAULT_LOW_THRESHOLD)
}

pub fn reputation_enabled() -> bool {
    !matches!(
        std::env::var("HSM_REPUTATION_ENABLED")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "off" | "no"
    )
}

pub fn reputation_tool_gate_enabled() -> bool {
    matches!(
        std::env::var("HSM_REPUTATION_TOOL_GATE")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "on" | "yes"
    )
}

pub async fn query_reputation(query: &str) -> ReputationObservation {
    let query = query.trim();
    if query.is_empty() {
        return ReputationObservation::unavailable("", "empty reputation query");
    }
    if !reputation_enabled() {
        return ReputationObservation::unavailable(query, "reputation disabled");
    }

    let timeout_ms = std::env::var("HSM_REPUTATION_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(100, 30_000);
    let client = match Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
    {
        Ok(client) => client,
        Err(e) => return ReputationObservation::unavailable(query, e.to_string()),
    };
    let url = format!("{}/reputation", reputation_base_url());
    let resp = match client.get(&url).query(&[("query", query)]).send().await {
        Ok(resp) => resp,
        Err(e) => return ReputationObservation::unavailable(query, e.to_string()),
    };
    let status = resp.status();
    let body = match resp.json::<Value>().await {
        Ok(body) => body,
        Err(e) => return ReputationObservation::unavailable(query, e.to_string()),
    };
    if !status.is_success() {
        return ReputationObservation {
            query: query.to_string(),
            available: false,
            score: None,
            verdict: Some(format!("http_{}", status.as_u16())),
            reasons: vec![],
            low_reputation: false,
            source: reputation_base_url(),
            error: Some(format!("reputation-api HTTP {}", status.as_u16())),
            payload: body,
        };
    }
    observation_from_payload(query, body)
}

pub fn observation_from_payload(query: &str, payload: Value) -> ReputationObservation {
    let score = find_score(&payload).map(|s| s.clamp(0.0, 1.0));
    let verdict = find_string(&payload, &["verdict", "status", "decision", "label"]);
    let reasons = payload
        .get("reasons")
        .or_else(|| payload.get("signals"))
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let low_reputation = score
        .map(|s| s < reputation_low_threshold())
        .unwrap_or_else(|| {
            verdict
                .as_deref()
                .map(|v| {
                    let v = v.to_ascii_lowercase();
                    matches!(
                        v.as_str(),
                        "low" | "risky" | "risk" | "untrusted" | "blocked"
                    )
                })
                .unwrap_or(false)
        });

    ReputationObservation {
        query: query.to_string(),
        available: true,
        score,
        verdict,
        reasons,
        low_reputation,
        source: reputation_base_url(),
        error: None,
        payload,
    }
}

fn find_score(payload: &Value) -> Option<f64> {
    for key in ["score", "reputation", "confidence", "trust", "trust_score"] {
        if let Some(score) = payload.get(key).and_then(|v| v.as_f64()) {
            return Some(score);
        }
    }
    payload
        .get("reputation")
        .and_then(|v| v.get("score"))
        .and_then(|v| v.as_f64())
        .or_else(|| {
            payload
                .get("trust")
                .and_then(|v| v.get("score"))
                .and_then(|v| v.as_f64())
        })
}

fn find_string(payload: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| payload.get(*key).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub async fn record_reputation_event(
    pool: Option<&PgPool>,
    company_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_ref: Option<&str>,
    subject_type: &str,
    subject_ref: &str,
    event_kind: &str,
    observation: Option<&ReputationObservation>,
    payload: Value,
) {
    let Some(pool) = pool else {
        return;
    };
    let merged_payload = json!({
        "event": payload,
        "observation": observation,
    });
    let score = observation.and_then(|o| o.score);
    let verdict = observation.and_then(|o| o.verdict.clone());
    let source = observation
        .map(|o| o.source.clone())
        .unwrap_or_else(reputation_base_url);

    if let Err(error) = sqlx::query(
        r#"INSERT INTO company_reputation_events
           (company_id, task_id, run_id, agent_ref, subject_type, subject_ref, event_kind, score, verdict, source, payload)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(agent_ref)
    .bind(subject_type)
    .bind(subject_ref)
    .bind(event_kind)
    .bind(score)
    .bind(verdict)
    .bind(source)
    .bind(merged_payload)
    .execute(pool)
    .await
    {
        // Best-effort telemetry: a failed insert must stay non-fatal for the
        // caller, but it must not be invisible to operators.
        tracing::warn!(
            company_id = ?company_id,
            task_id = ?task_id,
            subject_type,
            subject_ref,
            event_kind,
            error = %error,
            "failed to persist reputation event"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_score_and_low_reputation() {
        let obs = observation_from_payload(
            "agent:operator",
            json!({"score": 0.12, "verdict": "risky", "reasons": ["failed rollback"]}),
        );
        assert!(obs.available);
        assert_eq!(obs.score, Some(0.12));
        assert!(obs.low_reputation);
        assert_eq!(obs.reasons, vec!["failed rollback"]);
    }

    #[test]
    fn parses_nested_score() {
        let obs = observation_from_payload("tool:bash", json!({"trust": {"score": 0.91}}));
        assert_eq!(obs.score, Some(0.91));
        assert!(!obs.low_reputation);
    }
}
