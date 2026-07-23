//! FTS5 + vector hybrid retriever (bead hsm-memory-retrieval-benchmark-1lq;
//! default adopted by hsm-adopt-minmax-hybrid-retrieval-mfp).
//!
//! The "dumb hybrid" recipe benchmarked against HSM-II's
//! embedding+context+graph-centrality blend: SQLite FTS5 (BM25 keyword) fused
//! with dense-vector cosine similarity, min-max normalized per side. The
//! default is the MEASURED winner, keyword-dominant 30/70
//! (semantic 0.30 / keyword 0.70) — the only 6-arm benchmark arm that beat
//! BM25 alone (recall@10 0.7517 vs 0.7315, hit@10 0.8460 vs 0.8360; see
//! `docs/company-os/evidence/RETRIEVAL_BENCHMARK.md`). This module is the
//! measurable comparable — a small, dependency-light retriever with
//! deterministic ranking — not the eval run itself (which drives it over the
//! LongMemEval corpus).
//!
//! The embedding source is injected (documents and queries arrive already
//! embedded), so ranking is testable without an LLM or network.

use rusqlite::Connection;

/// Fusion weights. `semantic + keyword` need not sum to 1; scores are combined
/// linearly after each side is min-max normalized to `[0, 1]` within the
/// candidate set.
#[derive(Clone, Copy, Debug)]
pub struct HybridWeights {
    pub semantic: f64,
    pub keyword: f64,
}

impl Default for HybridWeights {
    fn default() -> Self {
        // Keyword-dominant 30/70 min-max fusion, the measured winner of the
        // pooled-LongMemEval 6-arm benchmark (RETRIEVAL_BENCHMARK.md). The
        // measured regime was local `qwen3-embedding:0.6b` embeddings over
        // 2000-char session heads; grok-build's original semantic-heavy 70/30
        // split lost to BM25 alone there and was rejected.
        Self {
            semantic: 0.30,
            keyword: 0.70,
        }
    }
}

impl HybridWeights {
    /// BM25-only retrieval: the zero-embedding-cost fallback. The semantic
    /// side contributes nothing, so ranking is exactly FTS5 BM25 (documents
    /// still need a non-empty placeholder embedding to index).
    #[must_use]
    pub fn keyword_only() -> Self {
        Self {
            semantic: 0.0,
            keyword: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Retrieved {
    pub id: String,
    pub score: f64,
    pub semantic: f64,
    pub keyword: f64,
}

struct Document {
    id: String,
    embedding: Vec<f32>,
}

/// In-memory hybrid index: an FTS5 table for BM25 plus parallel dense vectors.
pub struct HybridRetriever {
    conn: Connection,
    documents: Vec<Document>,
    weights: HybridWeights,
}

impl HybridRetriever {
    /// # Errors
    ///
    /// Fails if the in-memory FTS5 table cannot be created (the bundled
    /// SQLite must include FTS5 — it does; `run_store` relies on it too).
    pub fn new(weights: HybridWeights) -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            r#"CREATE VIRTUAL TABLE docs_fts USING fts5(
                   doc_id UNINDEXED,
                   body,
                   tokenize = 'porter unicode61'
               );"#,
        )?;
        Ok(Self {
            conn,
            documents: Vec::new(),
            weights,
        })
    }

    /// Indexes one document with its dense embedding.
    ///
    /// # Errors
    ///
    /// Fails on an FTS5 insert error, or when `embedding` is empty or its
    /// dimension disagrees with previously indexed documents (a mismatched
    /// vector space would make cosine meaningless).
    pub fn index(
        &mut self,
        id: impl Into<String>,
        text: &str,
        embedding: Vec<f32>,
    ) -> rusqlite::Result<()> {
        if embedding.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName(
                "embedding must be non-empty".to_owned(),
            ));
        }
        if let Some(first) = self.documents.first() {
            if first.embedding.len() != embedding.len() {
                return Err(rusqlite::Error::InvalidParameterName(format!(
                    "embedding dimension {} disagrees with index dimension {}",
                    embedding.len(),
                    first.embedding.len()
                )));
            }
        }
        let id = id.into();
        self.conn.execute(
            "INSERT INTO docs_fts(doc_id, body) VALUES (?1, ?2)",
            rusqlite::params![id, text],
        )?;
        self.documents.push(Document { id, embedding });
        Ok(())
    }

    /// Retrieves the top `k` documents for a query, fusing normalized BM25 and
    /// cosine scores by the configured weights.
    ///
    /// # Errors
    ///
    /// Fails on an FTS5 query error, or when `query_embedding` does not match
    /// the index dimension.
    pub fn retrieve(
        &self,
        query_text: &str,
        query_embedding: &[f32],
        k: usize,
    ) -> rusqlite::Result<Vec<Retrieved>> {
        if let Some(first) = self.documents.first() {
            if first.embedding.len() != query_embedding.len() {
                return Err(rusqlite::Error::InvalidParameterName(
                    "query embedding dimension disagrees with the index".to_owned(),
                ));
            }
        }

        // Keyword side: raw BM25 per doc (FTS5 returns more-negative = better),
        // mapped to a higher-is-better score. Docs with no lexical hit get 0.
        let keyword_raw = self.bm25_scores(query_text)?;

        // Semantic side: cosine over every indexed doc.
        let mut semantic_raw: Vec<(String, f64)> = Vec::with_capacity(self.documents.len());
        for doc in &self.documents {
            semantic_raw.push((
                doc.id.clone(),
                cosine_similarity(query_embedding, &doc.embedding),
            ));
        }

        let keyword_norm = min_max_normalize(&keyword_raw);
        let semantic_norm = min_max_normalize(&semantic_raw);

        let mut fused: Vec<Retrieved> = self
            .documents
            .iter()
            .map(|doc| {
                let keyword = lookup(&keyword_norm, &doc.id);
                let semantic = lookup(&semantic_norm, &doc.id);
                Retrieved {
                    id: doc.id.clone(),
                    score: self.weights.semantic * semantic + self.weights.keyword * keyword,
                    semantic,
                    keyword,
                }
            })
            .collect();
        // Deterministic order: score desc, then id asc for stable ties.
        fused.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.id.cmp(&b.id))
        });
        fused.truncate(k);
        Ok(fused)
    }

    /// Per-document BM25 for `query_text`. FTS5's `bm25()` is more negative for
    /// better matches; we negate so larger = better. Non-matching docs are
    /// absent (treated as 0 after normalization).
    fn bm25_scores(&self, query_text: &str) -> rusqlite::Result<Vec<(String, f64)>> {
        let sanitized = sanitize_fts_query(query_text);
        if sanitized.is_empty() {
            return Ok(Vec::new());
        }
        let mut statement = self
            .conn
            .prepare("SELECT doc_id, bm25(docs_fts) FROM docs_fts WHERE docs_fts MATCH ?1")?;
        let rows = statement.query_map(rusqlite::params![sanitized], |row| {
            Ok((row.get::<_, String>(0)?, -row.get::<_, f64>(1)?))
        })?;
        rows.collect()
    }
}

/// Escapes an FTS5 MATCH query by quoting each token, so arbitrary user text
/// (with `-`, `"`, `*`, `:` etc.) can never be interpreted as FTS5 operators.
fn sanitize_fts_query(query: &str) -> String {
    query
        .split_whitespace()
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .map(|token| {
            let escaped = token.replace('"', "");
            format!("\"{escaped}\"")
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn min_max_normalize(scores: &[(String, f64)]) -> Vec<(String, f64)> {
    let (min, max) = scores
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), (_, value)| {
            (lo.min(*value), hi.max(*value))
        });
    let span = max - min;
    scores
        .iter()
        .map(|(id, value)| {
            let normalized = if span > f64::EPSILON {
                (value - min) / span
            } else {
                // All equal (or single element): every present score is a
                // full match on this side. Must be 1.0, NOT 0.0 — a lone
                // keyword hit mapped to 0.0 would collide with the absent
                // docs (also 0.0) and lose its signal entirely.
                1.0
            };
            (id.clone(), normalized)
        })
        .collect()
}

fn lookup(scores: &[(String, f64)], id: &str) -> f64 {
    scores
        .iter()
        .find(|(candidate, _)| candidate == id)
        .map_or(0.0, |(_, value)| *value)
}

/// Cosine similarity in `[-1, 1]`; returns 0 for a zero-norm vector.
fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += f64::from(*x) * f64::from(*y);
        norm_a += f64::from(*x) * f64::from(*x);
        norm_b += f64::from(*y) * f64::from(*y);
    }
    if norm_a <= f64::EPSILON || norm_b <= f64::EPSILON {
        return 0.0;
    }
    dot / (norm_a.sqrt() * norm_b.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retriever() -> HybridRetriever {
        HybridRetriever::new(HybridWeights::default()).unwrap()
    }

    #[test]
    fn keyword_match_ranks_above_unrelated_doc() {
        let mut index = retriever();
        // Orthogonal embeddings so the keyword side decides.
        index
            .index("db", "the postgres database migration", vec![1.0, 0.0])
            .unwrap();
        index
            .index("cat", "a fluffy orange cat napping", vec![0.0, 1.0])
            .unwrap();
        let results = index
            .retrieve("postgres migration", &[0.5, 0.5], 2)
            .unwrap();
        assert_eq!(results[0].id, "db");
        assert!(results[0].keyword > results[1].keyword);
    }

    #[test]
    fn semantic_match_wins_when_keywords_are_absent() {
        let mut index = retriever();
        // Query shares NO tokens with either doc, so only the vector decides.
        index
            .index("near", "alpha bravo charlie", vec![1.0, 0.0])
            .unwrap();
        index
            .index("far", "delta echo foxtrot", vec![0.0, 1.0])
            .unwrap();
        let results = index.retrieve("zzz", &[0.98, 0.2], 2).unwrap();
        assert_eq!(results[0].id, "near");
        assert_eq!(results[0].keyword, 0.0, "no lexical overlap");
        assert!(results[0].semantic > results[1].semantic);
    }

    #[test]
    fn default_weighting_is_keyword_dominant_thirty_seventy() {
        // A doc that is a strong keyword hit but semantically opposite vs a
        // doc that is a weak keyword hit but semantically aligned: the adopted
        // 30/70 default must put the term-dense doc on top.
        let mut index = retriever();
        index
            .index("kw", "quantum quantum quantum", vec![0.0, 1.0])
            .unwrap();
        index
            .index("sem", "quantum physics", vec![1.0, 0.0])
            .unwrap();
        let results = index.retrieve("quantum", &[1.0, 0.0], 2).unwrap();
        assert_eq!(
            results[0].id, "kw",
            "the adopted 30/70 default is keyword-dominant"
        );

        // The rejected semantic-heavy split stays expressible, and reorders.
        let mut semantic_heavy = HybridRetriever::new(HybridWeights {
            semantic: 0.7,
            keyword: 0.3,
        })
        .unwrap();
        semantic_heavy
            .index("kw", "quantum quantum quantum", vec![0.0, 1.0])
            .unwrap();
        semantic_heavy
            .index("sem", "quantum physics", vec![1.0, 0.0])
            .unwrap();
        let flipped = semantic_heavy.retrieve("quantum", &[1.0, 0.0], 2).unwrap();
        assert_eq!(
            flipped[0].id, "sem",
            "semantic-heavy fusion should prefer the aligned doc"
        );
    }

    #[test]
    fn keyword_only_fallback_ranks_by_bm25_alone() {
        let mut index = HybridRetriever::new(HybridWeights::keyword_only()).unwrap();
        // The semantically aligned doc must NOT benefit from its vector: with
        // keyword-only weights the term-dense doc wins outright.
        index
            .index("kw", "quantum quantum quantum", vec![0.0, 1.0])
            .unwrap();
        index
            .index("sem", "quantum physics", vec![1.0, 0.0])
            .unwrap();
        let results = index.retrieve("quantum", &[1.0, 0.0], 2).unwrap();
        assert_eq!(results[0].id, "kw");
        for result in &results {
            assert!(
                (result.score - result.keyword).abs() < 1e-12,
                "with keyword-only weights the fused score IS the BM25 side"
            );
        }
        assert!(results[0].score > results[1].score);
    }

    #[test]
    fn fts_operators_in_the_query_are_neutralized() {
        let mut index = retriever();
        index.index("a", "hello world", vec![1.0, 0.0]).unwrap();
        // A raw FTS5 operator string must not error or match everything.
        let results = index
            .retrieve("\"unterminated AND -NOT*", &[1.0, 0.0], 1)
            .unwrap();
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn dimension_mismatch_is_rejected() {
        let mut index = retriever();
        index.index("a", "text", vec![1.0, 0.0]).unwrap();
        assert!(index.index("b", "text", vec![1.0, 0.0, 0.0]).is_err());
        assert!(index.retrieve("text", &[1.0, 0.0, 0.0], 1).is_err());
    }

    #[test]
    fn empty_query_returns_by_semantic_only_without_error() {
        let mut index = retriever();
        index.index("a", "content", vec![1.0, 0.0]).unwrap();
        index.index("b", "content", vec![0.0, 1.0]).unwrap();
        let results = index.retrieve("   ", &[1.0, 0.0], 2).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].id, "a");
        assert!(results.iter().all(|r| r.keyword == 0.0));
    }
}
