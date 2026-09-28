//! LLM inference engine.

use super::CacheManager;
use anyhow::bail;

/// Local inference boundary. Loading fails until a model backend is wired in.
pub struct LlmEngine {
    _model_id: String,
    _config: super::FrankenConfig,
}

impl LlmEngine {
    /// Load a model
    pub async fn load(model_id: &str, config: super::FrankenConfig) -> anyhow::Result<Self> {
        let _ = config;
        bail!("local inference is unavailable: no model backend is configured for {model_id}")
    }

    /// Generate text
    pub async fn generate(
        &mut self,
        _prompt: &str,
        params: GenerationParams,
        cache: &mut CacheManager,
    ) -> anyhow::Result<String> {
        let _ = cache;
        let _ = params;
        bail!("local inference is unavailable: no model backend is configured")
    }

    /// Get embeddings
    pub async fn embed(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
        bail!("local embeddings are unavailable: no model backend is configured")
    }
}

/// Inference configuration
#[derive(Clone, Debug)]
pub struct InferenceConfig {
    pub batch_size: usize,
    pub max_sequence_length: usize,
    pub use_flash_attention: bool,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        Self {
            batch_size: 1,
            max_sequence_length: 2048,
            use_flash_attention: true,
        }
    }
}

/// Generation parameters
#[derive(Clone, Debug)]
pub struct GenerationParams {
    pub max_tokens: usize,
    pub temperature: f64,
    pub top_p: f64,
    pub top_k: usize,
    pub repetition_penalty: f64,
}

impl Default for GenerationParams {
    fn default() -> Self {
        Self {
            max_tokens: 100,
            temperature: 0.7,
            top_p: 0.9,
            top_k: 40,
            repetition_penalty: 1.1,
        }
    }
}

/// Streaming generator
#[derive(Default)]
pub struct StreamingGenerator {
    buffer: String,
    emitted: String,
}

impl StreamingGenerator {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            emitted: String::new(),
        }
    }

    pub fn next_token(&mut self, token: &str) -> Option<&str> {
        self.buffer.push_str(token);
        if self.buffer.ends_with(' ') || self.buffer.ends_with('\n') {
            self.emitted.clear();
            self.emitted.push_str(self.buffer.trim());
            self.buffer.clear();
            Some(&self.emitted)
        } else {
            None
        }
    }
}
