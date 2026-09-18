//! Provider-neutral, confidence-bearing classification.
//!
//! JEV is deliberately a *judge* provider rather than an [`super::LlmProvider`]:
//! its System One API selects an answer from a bounded choice set, and cannot
//! produce an ordinary chat completion.  Keeping that distinction in the type
//! system means `HSM_LLM_PROVIDER_ORDER=jev` can never accidentally route an
//! agent's free-form turn to a classification endpoint.
//!
//! Configure the ordered backend chain with `HSM_JUDGE_PROVIDER_ORDER`, for
//! example `jev,model`.  `jev` (also accepted as `typesafe`) uses
//! `TYPESAFE_API_KEY`, `TYPESAFE_BASE_URL`, and `TYPESAFE_DEFAULT_MODEL`; the
//! `model` backend delegates to the normal LLM provider chain and is useful
//! when JEV is intentionally unavailable.

use std::collections::BTreeMap;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use reqwest::{redirect::Policy as RedirectPolicy, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::warn;

use super::{LlmClient, LlmRequest, Message};

/// The provider that returned a classification.  This is separate from the
/// generation provider because JEV's output contract is categorically typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgeProvider {
    /// TypeSafe's JEV System One decision model.
    Jev,
    /// A normal Company OS LLM constrained to the judge response envelope.
    Model,
}

impl JudgeProvider {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Jev => "jev",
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
    /// Reject invalid choice spaces before dispatch. JEV's documented ceiling
    /// is 255 choices, and a one-choice classifier cannot communicate a real
    /// decision or calibrated uncertainty.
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
    /// Probability mass for the selected answer.  Model fallbacks expose 1.0
    /// because their text-only protocol cannot prove a calibrated distribution.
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
    Jev(JevClient),
    Model(LlmClient),
}

impl JudgeBackend {
    const fn provider(&self) -> JudgeProvider {
        match self {
            Self::Jev(_) => JudgeProvider::Jev,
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
    /// Build the configured provider chain.  The default is JEV when its key
    /// exists, followed by a normal-model fallback when the regular LLM client
    /// can be initialized.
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
                if std::env::var("TYPESAFE_API_KEY").is_ok_and(|key| !key.trim().is_empty()) {
                    defaults.push("jev".to_owned());
                }
                defaults.push("model".to_owned());
                defaults
            });

        let mut backends = Vec::new();
        for token in tokens {
            match token.as_str() {
                "jev" | "typesafe" => match JevClient::from_env() {
                    Ok(client) => backends.push(JudgeBackend::Jev(client)),
                    Err(error) => warn!(%error, "JEV judge provider is unavailable"),
                },
                "model" | "llm" => match LlmClient::new() {
                    Ok(client) => backends.push(JudgeBackend::Model(client)),
                    Err(error) => warn!(%error, "model judge provider is unavailable"),
                },
                unknown => warn!(%unknown, "unknown judge provider; expected jev|model"),
            }
        }
        if backends.is_empty() {
            bail!(
                "no judge providers are configured; set TYPESAFE_API_KEY or configure a normal LLM provider"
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
                JudgeBackend::Jev(client) => client.judge(&request).await,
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
struct JevClient {
    http: Client,
    api_key: String,
    base_url: String,
    model: String,
}

impl JevClient {
    fn from_env() -> Result<Self> {
        let api_key = std::env::var("TYPESAFE_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .context("TYPESAFE_API_KEY is unset")?;
        let base_url = std::env::var("TYPESAFE_BASE_URL")
            .unwrap_or_else(|_| "https://api.typesafe.ai".to_owned())
            .trim_end_matches('/')
            .to_owned();
        if base_url.is_empty() {
            bail!("TYPESAFE_BASE_URL must not be empty");
        }
        let model =
            std::env::var("TYPESAFE_DEFAULT_MODEL").unwrap_or_else(|_| "jev-latest".to_owned());
        let http = Client::builder()
            .timeout(super::http_timeout())
            .redirect(RedirectPolicy::none())
            .build()?;
        Ok(Self {
            http,
            api_key,
            base_url,
            model,
        })
    }

    async fn judge(&self, request: &JudgeRequest) -> Result<JudgeResponse> {
        let started = Instant::now();
        let response = self
            .http
            .post(format!("{}/v1/systemone", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&json!({
                "state": request.state,
                "model": self.model,
                "questions": {
                    "judge": {
                        "type": "choice",
                        "instructions": request.instructions,
                        "criteria": request.choices,
                    }
                }
            }))
            .send()
            .await
            .context("JEV request failed")?;
        let status = response.status();
        let body = response
            .text()
            .await
            .context("could not read JEV response")?;
        if !status.is_success() {
            bail!(
                "JEV returned HTTP {}: {}",
                status.as_u16(),
                body.chars().take(500).collect::<String>()
            );
        }
        let mut parsed = parse_jev_response(&body, request)?;
        parsed.latency_ms = started.elapsed().as_millis() as u64;
        Ok(parsed)
    }
}

#[derive(Deserialize)]
struct JevWireResponse {
    model: String,
    #[serde(default)]
    usage: JevWireUsage,
    answers: BTreeMap<String, JevWireAnswer>,
}

#[derive(Default, Deserialize)]
struct JevWireUsage {
    input_tokens: Option<usize>,
    output_tokens: Option<usize>,
}

#[derive(Deserialize)]
struct JevWireAnswer {
    #[serde(rename = "type")]
    answer_type: String,
    choice: String,
    confidence: f64,
    probabilities: BTreeMap<String, f64>,
}

fn parse_jev_response(body: &str, request: &JudgeRequest) -> Result<JudgeResponse> {
    let wire: JevWireResponse = serde_json::from_str(body).context("JEV returned invalid JSON")?;
    let answer = wire
        .answers
        .get("judge")
        .context("JEV response omitted the judge answer")?;
    if answer.answer_type != "choice" {
        bail!(
            "JEV judge answer has unexpected type {:?}",
            answer.answer_type
        );
    }
    validate_distribution(
        &answer.choice,
        answer.confidence,
        &answer.probabilities,
        request,
    )?;
    Ok(JudgeResponse {
        choice: answer.choice.clone(),
        confidence: answer.confidence,
        probabilities: answer.probabilities.clone(),
        provider: JudgeProvider::Jev,
        model: wire.model,
        input_tokens: wire.usage.input_tokens,
        output_tokens: wire.usage.output_tokens,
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
    fn jev_response_preserves_the_calibrated_distribution() {
        let response = parse_jev_response(
            r#"{"model":"jev-latest","usage":{"input_tokens":12,"output_tokens":0},"answers":{"judge":{"type":"choice","choice":"unexpected_stop","confidence":0.8,"probabilities":{"completed":0.2,"unexpected_stop":0.8}}}}"#,
            &request(),
        )
        .unwrap();
        assert_eq!(response.provider, JudgeProvider::Jev);
        assert_eq!(response.choice, "unexpected_stop");
        assert_eq!(response.probabilities["completed"], 0.2);
    }

    #[test]
    fn malformed_provider_distribution_is_refused() {
        let error = parse_jev_response(
            r#"{"model":"jev-latest","answers":{"judge":{"type":"choice","choice":"unexpected_stop","confidence":0.8,"probabilities":{"completed":0.5,"unexpected_stop":0.8}}}}"#,
            &request(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("sum to 1"));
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
