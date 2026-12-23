//! Provider-neutral, confidence-bearing classification.
//!
//! Open JEV is deliberately a *judge* provider rather than an
//! [`super::LlmProvider`]: its local decision API selects an answer from a
//! bounded choice set, and cannot produce an ordinary chat completion. Keeping
//! that distinction in the type system means `HSM_LLM_PROVIDER_ORDER=openjev`
//! can never accidentally route an agent's free-form turn to a classification
//! endpoint.
//!
//! Configure the ordered backend chain with `HSM_JUDGE_PROVIDER_ORDER`, for
//! example `openjev,model`. `openjev` (also accepted as `jev`) uses the local
//! server from <https://github.com/zhihz/openjev> at `OPENJEV_BASE_URL`; the
//! `model` backend delegates to the normal LLM provider chain and is useful
//! when Open JEV is intentionally unavailable.

use std::collections::BTreeMap;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use reqwest::{redirect::Policy as RedirectPolicy, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::warn;

use super::{LlmClient, LlmRequest, Message};

/// The provider that returned a classification.  This is separate from the
/// generation provider because the judge output contract is categorically typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgeProvider {
    /// The independent, local Open JEV research preview.
    #[serde(rename = "openjev")]
    OpenJev,
    /// A normal Company OS LLM constrained to the judge response envelope.
    Model,
}

impl JudgeProvider {
    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenJev => "openjev",
            Self::Model => "model",
        }
    }
}

/// A bounded classification request.  Choices are intentionally a map, which
/// makes labels unique before a provider sees them.
#[derive(Clone, Debug)]
pub struct JudgeRequest {
    /// The facts to classify. Callers should pass structured state rather than
    /// concatenate untrusted content into the instructions.
    pub state: Value,
    /// What the classifier must decide.
    pub instructions: String,
    /// Mutually exclusive output labels and their caller-supplied criteria.
    pub choices: BTreeMap<String, Value>,
}

impl JudgeRequest {
    /// Reject invalid choice spaces before dispatch. Provider adapters can
    /// impose tighter limits (Open JEV accepts at most eight choices), and a
    /// one-choice classifier cannot communicate a real decision.
    pub fn validate(&self) -> Result<()> {
        if self.instructions.trim().is_empty() {
            bail!("judge instructions must not be empty");
        }
        if !(2..=255).contains(&self.choices.len()) {
            bail!(
                "judge choice count must be between 2 and 255, got {}",
                self.choices.len()
            );
        }
        if self.choices.keys().any(|label| label.trim().is_empty()) {
            bail!("judge choice labels must not be empty");
        }
        Ok(())
    }
}

/// The typed result every judge backend must provide.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JudgeResponse {
    pub choice: String,
    /// Probability mass for the selected answer. Open JEV explicitly reports
    /// this as an uncalibrated distribution conditional on supplied candidates.
    /// Model fallbacks expose 1.0 because their text-only protocol cannot
    /// provide a candidate distribution.
    pub confidence: f64,
    pub probabilities: BTreeMap<String, f64>,
    pub provider: JudgeProvider,
    pub model: String,
    pub input_tokens: Option<usize>,
    pub output_tokens: Option<usize>,
    pub latency_ms: u64,
}

#[derive(Clone)]
enum JudgeBackend {
    OpenJev(OpenJevClient),
    Model(Box<LlmClient>),
}

impl JudgeBackend {
    const fn provider(&self) -> JudgeProvider {
        match self {
            Self::OpenJev(_) => JudgeProvider::OpenJev,
            Self::Model(_) => JudgeProvider::Model,
        }
    }
}

/// Ordered classification provider chain.
#[derive(Clone)]
pub struct JudgeClient {
    backends: Vec<JudgeBackend>,
}

impl JudgeClient {
    /// Build an Open JEV-only client. Product surfaces that explicitly promise
    /// Open JEV use this constructor so a normal model fallback cannot be
    /// mistaken for Open JEV evidence.
    pub fn openjev_from_env() -> Result<Self> {
        Ok(Self {
            backends: vec![JudgeBackend::OpenJev(OpenJevClient::from_env()?)],
        })
    }

    /// Build the configured provider chain. The default includes Open JEV when
    /// its local base URL is explicitly configured, followed by a normal-model
    /// fallback when the regular LLM client can be initialized.
    pub fn from_env() -> Result<Self> {
        let configured = std::env::var("HSM_JUDGE_PROVIDER_ORDER").ok();
        let tokens: Vec<String> = configured
            .as_deref()
            .map(|order| {
                order
                    .split(',')
                    .map(|token| token.trim().to_ascii_lowercase())
                    .filter(|token| !token.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| {
                let mut defaults = Vec::new();
                if std::env::var("OPENJEV_BASE_URL").is_ok_and(|url| !url.trim().is_empty()) {
                    defaults.push("openjev".to_owned());
                }
                defaults.push("model".to_owned());
                defaults
            });

        let mut backends = Vec::new();
        for token in tokens {
            match token.as_str() {
                "openjev" | "jev" => match OpenJevClient::from_env() {
                    Ok(client) => backends.push(JudgeBackend::OpenJev(client)),
                    Err(error) => warn!(%error, "Open JEV judge provider is unavailable"),
                },
                "model" | "llm" => match LlmClient::new() {
                    Ok(client) => backends.push(JudgeBackend::Model(Box::new(client))),
                    Err(error) => warn!(%error, "model judge provider is unavailable"),
                },
                unknown => warn!(%unknown, "unknown judge provider; expected openjev|model"),
            }
        }
        if backends.is_empty() {
            bail!(
                "no judge providers are configured; set OPENJEV_BASE_URL or configure a normal LLM provider"
            );
        }
        Ok(Self { backends })
    }

    /// Classify once, failing over only when a backend cannot produce a valid
    /// typed result.  The returned provider and probability distribution are
    /// evidence; callers must record them if they use the decision operationally.
    pub async fn judge(&self, request: JudgeRequest) -> Result<JudgeResponse> {
        request.validate()?;
        let mut last_error = None;
        for backend in &self.backends {
            let result = match backend {
                JudgeBackend::OpenJev(client) => client.judge(&request).await,
                JudgeBackend::Model(client) => judge_with_model(client, &request).await,
            };
            match result {
                Ok(response) => return Ok(response),
                Err(error) => {
                    warn!(provider = backend.provider().label(), %error, "judge provider failed; trying next");
                    last_error = Some(error);
                }
            }
        }
        Err(anyhow!(
            "all judge providers failed; last error: {}",
            last_error.unwrap_or_else(|| anyhow!("no provider was attempted"))
        ))
    }
}

#[derive(Clone)]
struct OpenJevClient {
    http: Client,
    base_url: String,
}

impl OpenJevClient {
    fn from_env() -> Result<Self> {
        let base_url = std::env::var("OPENJEV_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8766".to_owned())
            .trim_end_matches('/')
            .to_owned();
        if base_url.is_empty() {
            bail!("OPENJEV_BASE_URL must not be empty");
        }
        let http = Client::builder()
            .timeout(super::http_timeout())
            .redirect(RedirectPolicy::none())
            .build()?;
        Ok(Self { http, base_url })
    }

    async fn judge(&self, request: &JudgeRequest) -> Result<JudgeResponse> {
        let started = Instant::now();
        let response = self
            .http
            .post(format!("{}/decide", self.base_url))
            .json(&build_openjev_request(request)?)
            .send()
            .await
            .context("Open JEV request failed")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .context("could not read Open JEV response")?;
        if !status.is_success() {
            bail!(
                "Open JEV returned HTTP {}: {}",
                status.as_u16(),
                body.chars().take(500).collect::<String>()
            );
        }
        let mut parsed = parse_openjev_response(&body, request)?;
        parsed.latency_ms = started.elapsed().as_millis() as u64;
        Ok(parsed)
    }
}

fn build_openjev_request(request: &JudgeRequest) -> Result<Value> {
    if !(2..=8).contains(&request.choices.len()) {
        bail!(
            "Open JEV choice count must be between 2 and 8, got {}",
            request.choices.len()
        );
    }
    if request.instructions.chars().count() > 2_000 {
        bail!("Open JEV question exceeds 2000 characters");
    }
    let state = match &request.state {
        Value::String(value) => value.clone(),
        value => serde_json::to_string(value)?,
    };
    if state.trim().is_empty() || state.chars().count() > 20_000 {
        bail!("Open JEV state must contain between 1 and 20000 characters");
    }
    let options = request
        .choices
        .iter()
        .map(|(id, criteria)| {
            if id.chars().count() > 100 {
                bail!("Open JEV choice id exceeds 100 characters");
            }
            let description = match criteria {
                Value::String(value) => value.clone(),
                value => serde_json::to_string(value)?,
            };
            if description.trim().is_empty() || description.chars().count() > 2_000 {
                bail!("Open JEV choice description must contain between 1 and 2000 characters");
            }
            Ok(json!({ "id": id, "description": description }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "state": state,
        "questions": [{
            "id": "judge",
            "type": "choice",
            "question": request.instructions,
            "options": options,
        }]
    }))
}

#[derive(Deserialize)]
struct OpenJevWireResponse {
    results: Vec<OpenJevWireResult>,
    model_revision: Option<String>,
    artifact_sha256: Option<String>,
}

#[derive(Deserialize)]
struct OpenJevWireResult {
    id: String,
    #[serde(rename = "type")]
    answer_type: String,
    choice: String,
    probabilities: BTreeMap<String, f64>,
    input_tokens: Option<usize>,
}

fn parse_openjev_response(body: &str, request: &JudgeRequest) -> Result<JudgeResponse> {
    let wire: OpenJevWireResponse =
        serde_json::from_str(body).context("Open JEV returned invalid JSON")?;
    let answer = wire
        .results
        .iter()
        .find(|result| result.id == "judge")
        .context("Open JEV response omitted the judge result")?;
    if answer.answer_type != "choice" {
        bail!(
            "Open JEV judge result has unexpected type {:?}",
            answer.answer_type
        );
    }
    let confidence = *answer
        .probabilities
        .get(&answer.choice)
        .context("Open JEV probability missing for selected choice")?;
    validate_distribution(&answer.choice, confidence, &answer.probabilities, request)?;
    Ok(JudgeResponse {
        choice: answer.choice.clone(),
        confidence,
        probabilities: answer.probabilities.clone(),
        provider: JudgeProvider::OpenJev,
        model: wire
            .model_revision
            .or(wire.artifact_sha256)
            .unwrap_or_else(|| "openjev-local".to_owned()),
        input_tokens: answer.input_tokens,
        output_tokens: None,
        latency_ms: 0,
    })
}

fn validate_distribution(
    choice: &str,
    confidence: f64,
    probabilities: &BTreeMap<String, f64>,
    request: &JudgeRequest,
) -> Result<()> {
    if !request.choices.contains_key(choice) {
        bail!("judge selected an unknown choice {choice:?}");
    }
    if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
        bail!("judge confidence must be a probability, got {confidence}");
    }
    if probabilities.len() != request.choices.len()
        || probabilities
            .keys()
            .any(|label| !request.choices.contains_key(label))
    {
        bail!("judge probabilities do not cover exactly the requested choices");
    }
    if probabilities
        .values()
        .any(|probability| !probability.is_finite() || !(0.0..=1.0).contains(probability))
    {
        bail!("judge probabilities must be finite values in [0, 1]");
    }
    let sum: f64 = probabilities.values().sum();
    if (sum - 1.0).abs() > 0.001 {
        bail!("judge probabilities must sum to 1, got {sum}");
    }
    let chosen_probability = probabilities
        .get(choice)
        .context("judge probability missing for chosen label")?;
    if (chosen_probability - confidence).abs() > 0.001 {
        bail!("judge confidence contradicts selected-label probability");
    }
    let maximum = probabilities.values().copied().fold(0.0_f64, f64::max);
    if confidence + 0.001 < maximum {
        bail!("judge selected a choice that is not distribution-maximal");
    }
    Ok(())
}

async fn judge_with_model(client: &LlmClient, request: &JudgeRequest) -> Result<JudgeResponse> {
    let started = Instant::now();
    let choices: Vec<Value> = request
        .choices
        .iter()
        .map(|(label, criteria)| json!({ "label": label, "criteria": criteria }))
        .collect();
    let packet = json!({
        "state": request.state,
        "instructions": request.instructions,
        "choices": choices,
    });
    let response = client
        .chat(LlmRequest {
            model: client.default_model().to_owned(),
            messages: vec![
                Message::system(
                    "You are a strict classifier. Choose exactly one provided label. Return only JSON: {\"choice\":\"provided label\"}. Do not invent labels or add prose.",
                ),
                Message::user(serde_json::to_string(&packet)?),
            ],
            temperature: 0.0,
            max_tokens: Some(48),
            ..LlmRequest::default()
        })
        .await?;
    let selected = parse_model_choice(&response.content, request)?;
    let probabilities = request
        .choices
        .keys()
        .map(|label| (label.clone(), if label == &selected { 1.0 } else { 0.0 }))
        .collect();
    Ok(JudgeResponse {
        choice: selected,
        confidence: 1.0,
        probabilities,
        provider: JudgeProvider::Model,
        model: response.model,
        input_tokens: Some(response.usage.prompt_tokens),
        output_tokens: Some(response.usage.completion_tokens),
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

fn parse_model_choice(body: &str, request: &JudgeRequest) -> Result<String> {
    let value: Value =
        serde_json::from_str(body.trim()).context("model judge did not return JSON")?;
    let choice = value
        .get("choice")
        .and_then(Value::as_str)
        .context("model judge response omitted string choice")?;
    if !request.choices.contains_key(choice) {
        bail!("model judge selected an unknown choice {choice:?}");
    }
    Ok(choice.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> JudgeRequest {
        JudgeRequest {
            state: json!({"event": "tool exited before a final answer"}),
            instructions: "Classify this stop.".into(),
            choices: BTreeMap::from([
                ("completed".into(), json!("The work genuinely completed.")),
                (
                    "unexpected_stop".into(),
                    json!("The run stopped prematurely."),
                ),
            ]),
        }
    }

    #[test]
    fn openjev_response_preserves_the_candidate_distribution() {
        let response = parse_openjev_response(
            r#"{"results":[{"id":"judge","type":"choice","choice":"unexpected_stop","probabilities":{"completed":0.2,"unexpected_stop":0.8},"input_tokens":12,"calibration":"uncalibrated distribution conditional on supplied candidate labels"}],"elapsed_ms":41.2,"device":"mlx","model_revision":"cdbee75","artifact_sha256":"abc123","protocol_sha256":"def456","status":"instruction_baseline","implementation":"mlx-int8-v1"}"#,
            &request(),
        )
        .unwrap();
        assert_eq!(response.provider, JudgeProvider::OpenJev);
        assert_eq!(response.choice, "unexpected_stop");
        assert_eq!(response.confidence, 0.8);
        assert_eq!(response.probabilities["completed"], 0.2);
        assert_eq!(response.model, "cdbee75");
        assert_eq!(response.input_tokens, Some(12));
    }

    #[test]
    fn malformed_provider_distribution_is_refused() {
        let error = parse_openjev_response(
            r#"{"results":[{"id":"judge","type":"choice","choice":"unexpected_stop","probabilities":{"completed":0.5,"unexpected_stop":0.8},"input_tokens":12}],"model_revision":"cdbee75"}"#,
            &request(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("sum to 1"));
    }

    #[test]
    fn provider_choice_must_match_the_distribution_winner() {
        let error = parse_openjev_response(
            r#"{"results":[{"id":"judge","type":"choice","choice":"completed","probabilities":{"completed":0.2,"unexpected_stop":0.8},"input_tokens":12}],"model_revision":"cdbee75"}"#,
            &request(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("distribution-maximal"));
    }

    #[test]
    fn openjev_request_uses_the_local_decide_contract() {
        let wire = build_openjev_request(&request()).unwrap();
        assert_eq!(
            wire["state"],
            r#"{"event":"tool exited before a final answer"}"#
        );
        assert_eq!(wire["questions"][0]["id"], "judge");
        assert_eq!(wire["questions"][0]["type"], "choice");
        assert_eq!(wire["questions"][0]["question"], "Classify this stop.");
        assert_eq!(wire["questions"][0]["options"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn openjev_request_refuses_more_than_eight_candidates() {
        let request = JudgeRequest {
            state: json!({}),
            instructions: "pick".into(),
            choices: (0..9)
                .map(|index| (index.to_string(), json!(format!("choice {index}"))))
                .collect(),
        };
        let error = build_openjev_request(&request).unwrap_err();
        assert!(error.to_string().contains("between 2 and 8"));
    }

    #[test]
    fn model_fallback_cannot_invent_a_label() {
        let error = parse_model_choice(r#"{"choice":"retry_forever"}"#, &request()).unwrap_err();
        assert!(error.to_string().contains("unknown choice"));
    }

    #[test]
    fn judge_request_requires_a_real_bounded_decision() {
        let mut one_choice = request();
        one_choice.choices.remove("completed");
        assert!(one_choice.validate().is_err());

        let many_choices = JudgeRequest {
            state: json!({}),
            instructions: "pick".into(),
            choices: (0..256)
                .map(|index| (index.to_string(), Value::Null))
                .collect(),
        };
        assert!(many_choices.validate().is_err());
    }
}
