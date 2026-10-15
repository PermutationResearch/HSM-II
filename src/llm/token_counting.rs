//! Per-model token counters, shared process-wide.
//!
//! [`counter_for_model`] picks the most exact counter available for a model
//! route:
//!
//! 1. The model's own `tokenizer.json`, when this build has the
//!    `hf-tokenizers` feature and `HSM_TOKENIZER_DIR` holds
//!    `<model key>.json` (see [`model_key`]). Open-weight models only:
//!    hosted vendors do not publish their tokenizers.
//! 2. A ratio learned from the prompt token counts providers report in
//!    `usage` ([`observe_prompt_usage`]). This is how hosted models
//!    (Anthropic, OpenAI, Gemini) get route-specific counts without a
//!    `count_tokens` round-trip on every budget check.
//! 3. Bytes ÷ 4, which is also what (2) returns until it has
//!    [`hsm_agent_context::CALIBRATION_MIN_SAMPLES`] observations.
//!
//! Tokenizer files are looked up once per model per process; add a file and
//! restart to pick it up. Decision record:
//! `docs/company-os/TOKEN_COUNTING.md`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use hsm_agent_context::{CalibratedTokenCounter, TokenCounter};
use serde_json::Value;

/// Directory holding `<model key>.json` tokenizer files.
pub const TOKENIZER_DIR_ENV: &str = "HSM_TOKENIZER_DIR";

static REGISTRY: LazyLock<TokenCounterRegistry> = LazyLock::new(|| {
    TokenCounterRegistry::new(
        std::env::var_os(TOKENIZER_DIR_ENV)
            .map(PathBuf::from)
            .filter(|dir| !dir.as_os_str().is_empty()),
    )
});

/// The process-wide counter for `model`.
pub fn counter_for_model(model: &str) -> Arc<dyn TokenCounter> {
    REGISTRY.counter_for_model(model)
}

/// Records that `prompt_bytes` of prompt material (message text plus tool
/// schemas) sent to `model` were billed as `reported_prompt_tokens`.
pub fn observe_prompt_usage(model: &str, prompt_bytes: usize, reported_prompt_tokens: u64) {
    REGISTRY.observe_prompt_usage(model, prompt_bytes, reported_prompt_tokens);
}

/// Prompt-material bytes of an OpenAI-shaped chat request body: message
/// text, tool-call names and arguments, and the serialized tool schemas.
/// JSON envelope bytes are excluded so the learned ratio matches counters
/// that see plain text.
pub fn openai_chat_prompt_bytes(body: &Value) -> usize {
    let messages = body["messages"].as_array().map_or(0, |messages| {
        messages.iter().map(openai_message_text_bytes).sum()
    });
    let tools = body["tools"]
        .as_array()
        .filter(|tools| !tools.is_empty())
        .and_then(|tools| serde_json::to_vec(tools).ok())
        .map_or(0, |encoded| encoded.len());
    messages + tools
}

fn openai_message_text_bytes(message: &Value) -> usize {
    let content = match &message["content"] {
        Value::String(text) => text.len(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .map(str::len)
            .sum(),
        _ => 0,
    };
    let tool_calls = message["tool_calls"].as_array().map_or(0, |calls| {
        calls
            .iter()
            .map(|call| {
                let function = &call["function"];
                function["name"].as_str().map_or(0, str::len)
                    + function["arguments"].as_str().map_or(0, str::len)
            })
            .sum()
    });
    content + tool_calls
}

/// Normalized identity of a model route: lower-cased, without an
/// `openrouter/` prefix, and with every character outside
/// `[a-z0-9._-]` replaced by `_` so it is also a safe file stem
/// (`qwen/qwen3-coder:free` → `qwen_qwen3-coder_free`).
pub fn model_key(model: &str) -> String {
    let lowered = model.trim().to_ascii_lowercase();
    let bare = lowered.strip_prefix("openrouter/").unwrap_or(&lowered);
    bare.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Counters keyed by [`model_key`].
pub struct TokenCounterRegistry {
    tokenizer_dir: Option<PathBuf>,
    /// `None` caches a miss so the directory is probed once per model.
    tokenizers: Mutex<HashMap<String, Option<Arc<dyn TokenCounter>>>>,
    calibrations: Mutex<HashMap<String, Arc<CalibratedTokenCounter>>>,
}

impl TokenCounterRegistry {
    pub fn new(tokenizer_dir: Option<PathBuf>) -> Self {
        #[cfg(not(feature = "hf-tokenizers"))]
        if let Some(dir) = tokenizer_dir.as_ref() {
            tracing::warn!(
                target: "hsm.token_counting",
                dir = %dir.display(),
                "{TOKENIZER_DIR_ENV} is set but this build lacks the hf-tokenizers feature; \
                 using provider-calibrated counts"
            );
        }
        Self {
            tokenizer_dir,
            tokenizers: Mutex::new(HashMap::new()),
            calibrations: Mutex::new(HashMap::new()),
        }
    }

    pub fn counter_for_model(&self, model: &str) -> Arc<dyn TokenCounter> {
        let key = model_key(model);
        if let Some(tokenizer) = self.tokenizer(&key) {
            return tokenizer;
        }
        self.calibration(&key)
    }

    pub fn observe_prompt_usage(
        &self,
        model: &str,
        prompt_bytes: usize,
        reported_prompt_tokens: u64,
    ) {
        self.calibration(&model_key(model))
            .observe(prompt_bytes, reported_prompt_tokens);
    }

    fn calibration(&self, key: &str) -> Arc<CalibratedTokenCounter> {
        Arc::clone(
            lock(&self.calibrations)
                .entry(key.to_owned())
                .or_insert_with(|| Arc::new(CalibratedTokenCounter::new())),
        )
    }

    fn tokenizer(&self, key: &str) -> Option<Arc<dyn TokenCounter>> {
        let dir = self.tokenizer_dir.as_ref()?;
        if let Some(cached) = lock(&self.tokenizers).get(key) {
            return cached.clone();
        }
        // Loaded outside the lock: a large tokenizer.json takes a while to
        // parse. A concurrent first lookup may load it twice; both agree.
        let loaded = load_tokenizer(dir, key);
        lock(&self.tokenizers)
            .entry(key.to_owned())
            .or_insert(loaded)
            .clone()
    }
}

#[cfg(feature = "hf-tokenizers")]
fn load_tokenizer(dir: &std::path::Path, key: &str) -> Option<Arc<dyn TokenCounter>> {
    let path = dir.join(format!("{key}.json"));
    if !path.is_file() {
        return None;
    }
    match hsm_agent_context::HfTokenizerCounter::from_file(&path, key) {
        Ok(counter) => Some(Arc::new(counter)),
        Err(error) => {
            tracing::warn!(
                target: "hsm.token_counting",
                path = %path.display(),
                %error,
                "tokenizer.json rejected; using provider-calibrated counts"
            );
            None
        }
    }
}

#[cfg(not(feature = "hf-tokenizers"))]
fn load_tokenizer(_dir: &std::path::Path, _key: &str) -> Option<Arc<dyn TokenCounter>> {
    None
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Map inserts are the only writes; a poisoned map is still consistent.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_agent_context::{TokenCountSource, CALIBRATION_MIN_SAMPLES};
    use serde_json::json;

    #[test]
    fn model_key_normalizes_route_spellings() {
        assert_eq!(
            model_key("openrouter/Qwen/Qwen3-Coder:free"),
            "qwen_qwen3-coder_free"
        );
        assert_eq!(model_key("qwen/qwen3-coder:free"), "qwen_qwen3-coder_free");
        assert_eq!(model_key(" claude-sonnet-5-5 "), "claude-sonnet-5-5");
        assert_eq!(model_key("../../etc/passwd"), ".._.._etc_passwd");
    }

    #[test]
    fn uncalibrated_models_count_bytes_over_four() {
        let registry = TokenCounterRegistry::new(None);
        let counter = registry.counter_for_model("anthropic/claude-sonnet-5-5");
        assert_eq!(counter.count_text(&"x".repeat(400)), 100);
        assert_eq!(counter.source(), TokenCountSource::Approximate);
    }

    #[test]
    fn provider_usage_calibrates_only_its_own_model_route() {
        let registry = TokenCounterRegistry::new(None);
        for _ in 0..CALIBRATION_MIN_SAMPLES {
            registry.observe_prompt_usage("openrouter/anthropic/claude-sonnet-5-5", 3_500, 1_000);
        }
        let calibrated = registry.counter_for_model("anthropic/claude-sonnet-5-5");
        assert_eq!(calibrated.count_text(&"x".repeat(3_500)), 1_000);
        assert!(matches!(
            calibrated.source(),
            TokenCountSource::ProviderCalibrated { samples: 3, .. }
        ));

        let other = registry.counter_for_model("openai/gpt-5");
        assert_eq!(other.count_text(&"x".repeat(3_500)), 875, "still bytes ÷ 4");
    }

    #[test]
    fn missing_tokenizer_file_falls_back_to_calibration() {
        let dir =
            std::env::temp_dir().join(format!("hsm-tokenizers-missing-{}", std::process::id()));
        let registry = TokenCounterRegistry::new(Some(dir));
        let counter = registry.counter_for_model("qwen/qwen3-coder");
        assert_eq!(counter.source(), TokenCountSource::Approximate);
    }

    #[cfg(feature = "hf-tokenizers")]
    #[test]
    fn tokenizer_file_wins_over_calibration() {
        let dir = std::env::temp_dir().join(format!("hsm-tokenizers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("acme_wordlevel-1.json"),
            r#"{"version":"1.0","truncation":null,"padding":null,"added_tokens":[],
                "normalizer":null,"pre_tokenizer":{"type":"Whitespace"},"post_processor":null,
                "decoder":null,"model":{"type":"WordLevel","vocab":{"[UNK]":0,"hi":1},
                "unk_token":"[UNK]"}}"#,
        )
        .unwrap();
        let registry = TokenCounterRegistry::new(Some(dir.clone()));
        for _ in 0..CALIBRATION_MIN_SAMPLES {
            registry.observe_prompt_usage("acme/wordlevel-1", 1_000, 1_000);
        }
        let counter = registry.counter_for_model("openrouter/acme/wordlevel-1");
        assert_eq!(counter.count_text("hi hi hi hi hi hi hi hi"), 8);
        assert_eq!(
            counter.source(),
            TokenCountSource::Tokenizer {
                name: "acme_wordlevel-1".into()
            }
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn openai_prompt_bytes_count_text_tool_calls_and_schemas() {
        let tools = json!([{"type": "function", "function": {"name": "f", "parameters": {}}}]);
        let body = json!({
            "model": "m",
            "messages": [
                {"role": "system", "content": "abcd"},
                {"role": "user", "content": [{"type": "text", "text": "ef"}]},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c", "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "c", "content": "ok"}
            ],
            "tools": tools.clone(),
        });
        let schema_bytes = serde_json::to_vec(&tools).unwrap().len();
        assert_eq!(
            openai_chat_prompt_bytes(&body),
            4 + 2 + 3 + 2 + schema_bytes
        );
        assert_eq!(
            openai_chat_prompt_bytes(&json!({"messages": [], "tools": []})),
            0
        );
    }
}
