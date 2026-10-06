//! Embedding engine for CASS skill retrieval.
//!
//! Vectors come from one of two spaces, recorded in
//! [`SkillEmbedding::model_version`] and never compared with each other:
//!
//! - **Semantic** (`semantic:<backend>:<model>:<dim>`): the Company OS
//!   embedding provider (`company_memory_hybrid::cached_embed_text`, Ollama or
//!   an OpenAI-compatible endpoint per `HSM_EMBED_BACKEND` / `HSM_EMBED_MODEL`).
//!   Opt in with `HSM_CASS_SEMANTIC_EMBEDDINGS=1`.
//! - **Lexical hash** ([`LEXICAL_HASH_SPACE`]): a deterministic hash of
//!   whitespace tokens. It rewards shared tokens only and carries no semantic
//!   similarity. It is the default, and the fallback once the provider fails.

use crate::skill::Skill;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// Environment switch that opts CASS into the semantic embedding provider.
pub const SEMANTIC_EMBEDDINGS_ENV: &str = "HSM_CASS_SEMANTIC_EMBEDDINGS";

/// Space label for lexical hash vectors.
pub const LEXICAL_HASH_SPACE: &str = "cass-lexical-hash-v1";

/// Vector embedding for a skill
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SkillEmbedding {
    pub skill_id: String,
    pub vector: Vec<f32>,
    pub dimension: usize,
    /// Embedding space that produced `vector`.
    pub model_version: String,
}

impl SkillEmbedding {
    pub fn new(skill_id: String, vector: Vec<f32>, model_version: impl Into<String>) -> Self {
        let dimension = vector.len();
        Self {
            skill_id,
            vector,
            dimension,
            model_version: model_version.into(),
        }
    }

    /// Calculate similarity with another embedding
    pub fn similarity(&self, other: &SkillEmbedding, metric: SimilarityMetric) -> f64 {
        // Vectors from different spaces are not comparable, even when their
        // widths happen to match.
        if self.model_version != other.model_version {
            return 0.0;
        }
        match metric {
            SimilarityMetric::Cosine => self.cosine_similarity(&other.vector),
            SimilarityMetric::Euclidean => self.euclidean_similarity(&other.vector),
            SimilarityMetric::DotProduct => self.dot_product(&other.vector),
        }
    }

    fn cosine_similarity(&self, other: &[f32]) -> f64 {
        if self.vector.len() != other.len() {
            return 0.0;
        }

        let dot: f32 = self
            .vector
            .iter()
            .zip(other.iter())
            .map(|(a, b)| a * b)
            .sum();
        let norm_a: f32 = self.vector.iter().map(|x| x * x).sum::<f32>().sqrt();
        let norm_b: f32 = other.iter().map(|x| x * x).sum::<f32>().sqrt();

        if norm_a == 0.0 || norm_b == 0.0 {
            return 0.0;
        }

        (dot / (norm_a * norm_b)) as f64
    }

    fn euclidean_similarity(&self, other: &[f32]) -> f64 {
        if self.vector.len() != other.len() {
            return 0.0;
        }

        let dist_sq: f32 = self
            .vector
            .iter()
            .zip(other.iter())
            .map(|(a, b)| (a - b).powi(2))
            .sum();

        let dist = dist_sq.sqrt();
        // Convert distance to similarity (0-1)
        1.0 / (1.0 + dist as f64)
    }

    fn dot_product(&self, other: &[f32]) -> f64 {
        self.vector
            .iter()
            .zip(other.iter())
            .map(|(a, b)| (*a * *b) as f64)
            .sum::<f64>()
    }
}

/// Similarity metrics for comparing embeddings
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum SimilarityMetric {
    Cosine,
    Euclidean,
    DotProduct,
}

/// Parse [`SEMANTIC_EMBEDDINGS_ENV`]; unset or unrecognised values keep the
/// lexical default.
fn semantic_embeddings_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

struct SemanticProvider {
    client: reqwest::Client,
    /// Cleared on the first provider failure, so an absent or hung provider
    /// costs one request per engine rather than one per skill.
    available: AtomicBool,
}

/// Embedding engine for generating skill embeddings
pub struct EmbeddingEngine {
    /// Width of lexical hash vectors; semantic vectors use the provider width.
    dimension: usize,
    semantic: Option<SemanticProvider>,
}

impl EmbeddingEngine {
    /// Lexical hash embeddings unless [`SEMANTIC_EMBEDDINGS_ENV`] opts in to
    /// the semantic provider.
    pub fn new() -> Self {
        Self::with_semantic_provider(semantic_embeddings_enabled(
            std::env::var(SEMANTIC_EMBEDDINGS_ENV).ok().as_deref(),
        ))
    }

    fn with_semantic_provider(enabled: bool) -> Self {
        Self {
            dimension: 384,
            semantic: enabled.then(|| SemanticProvider {
                client: reqwest::Client::new(),
                available: AtomicBool::new(true),
            }),
        }
    }

    /// Generate embedding for a skill
    pub async fn embed_skill(&self, skill: &Skill) -> anyhow::Result<SkillEmbedding> {
        let text = format!(
            "{} {} {:?}",
            skill.title,
            skill.principle,
            skill
                .when_to_apply
                .iter()
                .map(|c| &c.predicate)
                .collect::<Vec<_>>()
        );

        Ok(self.embed(skill.id.clone(), &text).await)
    }

    /// Generate embedding for arbitrary text
    pub async fn embed_text(&self, text: &str) -> anyhow::Result<SkillEmbedding> {
        Ok(self.embed("query".to_string(), text).await)
    }

    /// Semantic vector while the provider is enabled and healthy; otherwise a
    /// lexical hash vector labelled as such.
    async fn embed(&self, id: String, text: &str) -> SkillEmbedding {
        if let Some(provider) = &self.semantic {
            if !text.trim().is_empty() && provider.available.load(Ordering::Relaxed) {
                match crate::company_os::company_memory_hybrid::cached_embed_text(
                    &provider.client,
                    text,
                )
                .await
                {
                    Ok(vector) => {
                        let space = format!(
                            "semantic:{}",
                            crate::company_os::company_memory_hybrid::current_embedding_space()
                        );
                        return SkillEmbedding::new(id, vector, space);
                    }
                    Err(error) => {
                        provider.available.store(false, Ordering::Relaxed);
                        tracing::warn!(
                            %error,
                            "CASS semantic embedding provider unavailable; using lexical hash embeddings for this engine"
                        );
                    }
                }
            }
        }
        SkillEmbedding::new(id, self.lexical_hash_vector(text), LEXICAL_HASH_SPACE)
    }

    /// Deterministic lexical hash vector.
    ///
    /// Each whitespace token contributes its 64 hash bits, repeated across the
    /// vector and weighted by token position. Identical tokens overlap;
    /// synonyms, inflections, and paraphrases do not.
    fn lexical_hash_vector(&self, text: &str) -> Vec<f32> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let words: Vec<&str> = text.split_whitespace().collect();
        let mut embedding = vec![0.0f32; self.dimension];

        for (i, word) in words.iter().enumerate() {
            let mut hasher = DefaultHasher::new();
            word.hash(&mut hasher);
            let hash = hasher.finish();

            // Distribute hash values across dimensions. `d % 64` alone would
            // repeat the same 64 bits every 64 dimensions (dims 64..383 would
            // be copies of dims 0..63); mixing `d` itself into a per-dimension
            // hash gives each of the 384 dimensions an independent bit.
            // Using a signed +-1 contribution (instead of 0/1) keeps
            // components from being uniformly non-negative, which otherwise
            // inflates cosine similarity between unrelated texts.
            for (d, em) in embedding.iter_mut().enumerate() {
                let mut dim_hasher = DefaultHasher::new();
                hash.hash(&mut dim_hasher);
                d.hash(&mut dim_hasher);
                let bit = if dim_hasher.finish() & 1 == 1 { 1.0f32 } else { -1.0f32 };
                *em += bit * (1.0 / (i + 1) as f32);
            }
        }

        // Normalize
        let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for x in &mut embedding {
                *x /= norm;
            }
        }

        embedding
    }

    /// Batch embed multiple skills
    pub async fn embed_skills_batch(
        &self,
        skills: &[Skill],
    ) -> anyhow::Result<Vec<SkillEmbedding>> {
        let mut embeddings = Vec::with_capacity(skills.len());
        for skill in skills {
            embeddings.push(self.embed_skill(skill).await?);
        }
        Ok(embeddings)
    }

    /// Width of lexical hash vectors.
    pub fn dimension(&self) -> usize {
        self.dimension
    }
}

impl Default for EmbeddingEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embedding(model_version: &str) -> SkillEmbedding {
        SkillEmbedding::new("skill".to_string(), vec![0.6, 0.8], model_version)
    }

    #[test]
    fn similarity_refuses_to_compare_vectors_from_different_spaces() {
        let semantic = embedding("semantic:ollama:model:2");
        let lexical = embedding(LEXICAL_HASH_SPACE);
        for metric in [
            SimilarityMetric::Cosine,
            SimilarityMetric::Euclidean,
            SimilarityMetric::DotProduct,
        ] {
            assert_eq!(
                semantic.similarity(&lexical, metric),
                0.0,
                "{metric:?} compared vectors from different embedding spaces"
            );
        }
        let same_space = embedding("semantic:ollama:model:2");
        assert!((semantic.similarity(&same_space, SimilarityMetric::Cosine) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn semantic_provider_is_opt_in() {
        for value in [None, Some(""), Some("0"), Some("false"), Some("semantic")] {
            assert!(
                !semantic_embeddings_enabled(value),
                "{value:?} must keep the lexical default"
            );
        }
        for value in ["1", "true", " YES ", "on"] {
            assert!(
                semantic_embeddings_enabled(Some(value)),
                "{value:?} must enable the semantic provider"
            );
        }
    }

    #[tokio::test]
    async fn lexical_engine_labels_its_vectors_as_lexical() {
        let engine = EmbeddingEngine::with_semantic_provider(false);
        let query = engine.embed_text("rotate api keys").await.expect("embed");
        assert_eq!(query.model_version, LEXICAL_HASH_SPACE);
        assert_eq!(query.dimension, engine.dimension());
    }
}
