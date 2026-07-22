//! Retrieval benchmark over LongMemEval (bead
//! `hsm-memory-retrieval-benchmark-1lq`).
//!
//! ## What this measures, and what it deliberately does not
//!
//! The bead asks whether the "dumb hybrid" recipe (FTS5 BM25 + dense vectors)
//! competes with HSM-II's embedding+context+graph-centrality blend. This
//! module supplies the measurable half: a reproducible retrieval task with
//! real ground truth, plus the arms that can run offline.
//!
//! **Corpus construction (important, and a deviation worth stating).** Only
//! `longmemeval_oracle.json` is vendored locally, and in that variant each
//! question's haystack IS its answer set — every sampled question had
//! `haystack_session_ids == answer_session_ids`, so recall@k would be
//! trivially 1.0 and would measure nothing. We therefore pool every distinct
//! session across all questions into one corpus (940 sessions) and ask each
//! question to find its own answer sessions among all the others as
//! distractors. That is the same task shape as the upstream `_s`/`_m`
//! variants (bigger haystacks), constructed deterministically from what is
//! actually present. Numbers here are NOT comparable to published
//! LongMemEval scores — they are comparable *between arms measured here*,
//! which is what the adopt/reject decision needs.
//!
//! **Arms.** The BM25/keyword arm runs fully offline and is measured. The
//! semantic and fused-hybrid arms need real embeddings; they run only when
//! an embedder is supplied. We do not substitute a lexical stand-in for
//! embeddings — that would report a keyword score under a "semantic" label.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::eval::hybrid_retrieval::{HybridRetriever, HybridWeights};

/// One question with its ground-truth answer sessions.
#[derive(Clone, Debug)]
pub struct BenchQuery {
    pub question_id: String,
    pub question: String,
    pub answer_session_ids: BTreeSet<String>,
}

/// One indexable session: id plus flattened conversation text.
#[derive(Clone, Debug)]
pub struct BenchSession {
    pub session_id: String,
    pub text: String,
}

/// The pooled retrieval task.
#[derive(Clone, Debug)]
pub struct BenchCorpus {
    pub sessions: Vec<BenchSession>,
    pub queries: Vec<BenchQuery>,
}

/// Recall/precision at a set of cutoffs, plus how the task was shaped.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RetrievalMetrics {
    pub arm: String,
    pub queries: usize,
    pub corpus_sessions: usize,
    /// recall@k keyed by k: fraction of a query's answer sessions retrieved.
    pub recall_at_k: BTreeMap<usize, f64>,
    /// Fraction of queries with at least one answer session in the top k.
    pub hit_at_k: BTreeMap<usize, f64>,
}

#[derive(Deserialize)]
struct RawQuestion {
    question_id: String,
    question: String,
    haystack_session_ids: Vec<String>,
    haystack_sessions: Vec<Vec<RawTurn>>,
    answer_session_ids: Vec<String>,
}

#[derive(Deserialize)]
struct RawTurn {
    role: String,
    content: String,
}

/// Builds the pooled-distractor corpus from the oracle file.
///
/// Sessions are de-duplicated by id across questions (the same session id can
/// appear in several questions' haystacks); the first occurrence wins, which
/// is deterministic because the input file order is fixed.
///
/// # Errors
///
/// Fails when the corpus file cannot be read or parsed.
pub fn load_pooled_corpus(path: &std::path::Path) -> anyhow::Result<BenchCorpus> {
    let raw = std::fs::read_to_string(path)?;
    let questions: Vec<RawQuestion> = serde_json::from_str(&raw)?;
    let mut sessions: BTreeMap<String, String> = BTreeMap::new();
    let mut queries = Vec::with_capacity(questions.len());
    for question in questions {
        for (session_id, turns) in question
            .haystack_session_ids
            .iter()
            .zip(question.haystack_sessions.iter())
        {
            sessions.entry(session_id.clone()).or_insert_with(|| {
                turns
                    .iter()
                    .map(|turn| format!("{}: {}", turn.role, turn.content))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        }
        queries.push(BenchQuery {
            question_id: question.question_id,
            question: question.question,
            answer_session_ids: question.answer_session_ids.into_iter().collect(),
        });
    }
    Ok(BenchCorpus {
        sessions: sessions
            .into_iter()
            .map(|(session_id, text)| BenchSession { session_id, text })
            .collect(),
        queries,
    })
}

/// Runs the keyword-only (BM25) arm over the pooled corpus. Fully offline:
/// no embeddings, no network.
///
/// # Errors
///
/// Fails when the in-memory FTS5 index cannot be built or queried.
pub fn run_keyword_arm(
    corpus: &BenchCorpus,
    cutoffs: &[usize],
) -> anyhow::Result<RetrievalMetrics> {
    // Keyword-only fusion: the semantic arm contributes nothing, so this
    // measures BM25 alone rather than a hybrid with a fabricated vector side.
    let mut retriever = HybridRetriever::new(HybridWeights {
        semantic: 0.0,
        keyword: 1.0,
    })?;
    // The retriever requires a non-empty embedding, so every document gets the
    // SAME 1-d constant vector. Cosine is then uniform across documents and
    // normalizes to a constant, which multiplied by `semantic: 0.0`
    // contributes exactly nothing — this is BM25 measured alone, not a
    // stand-in vector dressed up as a semantic score.
    const INERT: [f32; 1] = [1.0];
    for session in &corpus.sessions {
        retriever.index(&session.session_id, &session.text, INERT.to_vec())?;
    }
    score_arm(corpus, cutoffs, "bm25_keyword_only", |query, max_k| {
        let ranked = retriever.retrieve(&query.question, &INERT, max_k)?;
        Ok(ranked.into_iter().map(|item| item.id).collect())
    })
}

/// Runs an arm whose semantic side uses REAL, caller-supplied embeddings
/// (never fabricated in here): the same fusion pipeline as the keyword arm,
/// with the given weights. Fails closed if any session or query embedding is
/// missing — a partially embedded corpus would silently distort recall.
///
/// # Errors
///
/// Missing embeddings, or index/query failures.
pub fn run_embedded_arm(
    corpus: &BenchCorpus,
    cutoffs: &[usize],
    weights: HybridWeights,
    arm: &str,
    session_embeddings: &BTreeMap<String, Vec<f32>>,
    query_embeddings: &BTreeMap<String, Vec<f32>>,
) -> anyhow::Result<RetrievalMetrics> {
    let mut retriever = HybridRetriever::new(weights)?;
    for session in &corpus.sessions {
        let embedding = session_embeddings.get(&session.session_id).ok_or_else(|| {
            anyhow::anyhow!("missing embedding for session {}", session.session_id)
        })?;
        retriever.index(&session.session_id, &session.text, embedding.clone())?;
    }
    score_arm(corpus, cutoffs, arm, |query, max_k| {
        let embedding = query_embeddings
            .get(&query.question_id)
            .ok_or_else(|| anyhow::anyhow!("missing embedding for query {}", query.question_id))?;
        let ranked = retriever.retrieve(&query.question, embedding, max_k)?;
        Ok(ranked.into_iter().map(|item| item.id).collect())
    })
}

/// Runs a fusion arm using HSM-II's OWN ranking primitive —
/// `company_memory_hybrid::reciprocal_rank_fusion_weighted` — instead of the
/// dumb hybrid's min-max score fusion.
///
/// This isolates ONE real component of the HSM-II blend (how ranked channels
/// are combined) and measures it on the identical task. The function is
/// imported, not reimplemented, so what runs here is production code. Session
/// ids are mapped to UUIDs by corpus index purely because that primitive is
/// typed on `Uuid`; the mapping is a bijection over the corpus and does not
/// affect ranking.
///
/// This is NOT the whole HSM-II blend: its context signals, graph centrality,
/// chunk lineage and Postgres-scoped surfaces are not exercised here.
///
/// # Errors
///
/// Missing embeddings, or index/query failures.
pub fn run_rrf_fusion_arm(
    corpus: &BenchCorpus,
    cutoffs: &[usize],
    weights: &[f64],
    arm: &str,
    session_embeddings: &BTreeMap<String, Vec<f32>>,
    query_embeddings: &BTreeMap<String, Vec<f32>>,
) -> anyhow::Result<RetrievalMetrics> {
    use crate::company_os::company_memory_hybrid::reciprocal_rank_fusion_weighted;

    // Index-derived ids: a bijection over the corpus, no uuid feature flags.
    let mut ids: BTreeMap<String, uuid::Uuid> = BTreeMap::new();
    let mut by_uuid: BTreeMap<uuid::Uuid, String> = BTreeMap::new();
    for (index, session) in corpus.sessions.iter().enumerate() {
        let id = uuid::Uuid::from_u128(index as u128 + 1);
        ids.insert(session.session_id.clone(), id);
        by_uuid.insert(id, session.session_id.clone());
    }
    let to_uuid = |session_id: &str| ids.get(session_id).copied().unwrap_or_default();

    // Two independent single-signal retrievers supply the ranked channels the
    // fusion combines — the same inputs the min-max arms fuse.
    const INERT: [f32; 1] = [1.0];
    let mut keyword = HybridRetriever::new(HybridWeights {
        semantic: 0.0,
        keyword: 1.0,
    })?;
    let mut semantic = HybridRetriever::new(HybridWeights {
        semantic: 1.0,
        keyword: 0.0,
    })?;
    for session in &corpus.sessions {
        let embedding = session_embeddings.get(&session.session_id).ok_or_else(|| {
            anyhow::anyhow!("missing embedding for session {}", session.session_id)
        })?;
        keyword.index(&session.session_id, &session.text, INERT.to_vec())?;
        semantic.index(&session.session_id, &session.text, embedding.clone())?;
    }

    score_arm(corpus, cutoffs, arm, |query, max_k| {
        let embedding = query_embeddings
            .get(&query.question_id)
            .ok_or_else(|| anyhow::anyhow!("missing embedding for query {}", query.question_id))?;
        // Rank deeper than the cutoff so the fusion has tail to work with.
        let depth = max_k * 4;
        let keyword_channel: Vec<uuid::Uuid> = keyword
            .retrieve(&query.question, &INERT, depth)?
            .into_iter()
            .map(|item| to_uuid(&item.id))
            .collect();
        let semantic_channel: Vec<uuid::Uuid> = semantic
            .retrieve(&query.question, embedding, depth)?
            .into_iter()
            .map(|item| to_uuid(&item.id))
            .collect();
        let fused =
            reciprocal_rank_fusion_weighted(&[semantic_channel, keyword_channel], weights, max_k);
        Ok(fused
            .into_iter()
            .filter_map(|id| by_uuid.get(&id).cloned())
            .collect())
    })
}

/// Shared recall/hit scoring over a ranking function.
fn score_arm(
    corpus: &BenchCorpus,
    cutoffs: &[usize],
    arm: &str,
    mut rank: impl FnMut(&BenchQuery, usize) -> anyhow::Result<Vec<String>>,
) -> anyhow::Result<RetrievalMetrics> {
    let max_k = cutoffs.iter().copied().max().unwrap_or(10);
    let mut recall_sums: BTreeMap<usize, f64> = cutoffs.iter().map(|k| (*k, 0.0)).collect();
    let mut hit_sums: BTreeMap<usize, f64> = cutoffs.iter().map(|k| (*k, 0.0)).collect();

    for query in &corpus.queries {
        let ranked_ids = rank(query, max_k)?;
        for &k in cutoffs {
            let top: BTreeSet<&str> = ranked_ids.iter().take(k).map(String::as_str).collect();
            let found = query
                .answer_session_ids
                .iter()
                .filter(|id| top.contains(id.as_str()))
                .count();
            let denominator = query.answer_session_ids.len().max(1) as f64;
            *recall_sums.get_mut(&k).expect("cutoff") += found as f64 / denominator;
            if found > 0 {
                *hit_sums.get_mut(&k).expect("cutoff") += 1.0;
            }
        }
    }
    let queries = corpus.queries.len().max(1) as f64;
    Ok(RetrievalMetrics {
        arm: arm.to_owned(),
        queries: corpus.queries.len(),
        corpus_sessions: corpus.sessions.len(),
        recall_at_k: recall_sums
            .into_iter()
            .map(|(k, sum)| (k, sum / queries))
            .collect(),
        hit_at_k: hit_sums
            .into_iter()
            .map(|(k, sum)| (k, sum / queries))
            .collect(),
    })
}

/// Expected recall@k for a retriever that ranks at random, the floor any
/// real arm must clear to be worth anything.
#[must_use]
pub fn random_baseline_recall(corpus: &BenchCorpus, k: usize) -> f64 {
    let n = corpus.sessions.len().max(1) as f64;
    (k as f64 / n).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corpus_path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("external/LongMemEval/data/longmemeval_oracle.json")
    }

    #[test]
    fn pooled_corpus_is_non_degenerate() {
        let path = corpus_path();
        if !path.exists() {
            eprintln!("skipping: LongMemEval corpus not vendored at {path:?}");
            return;
        }
        let corpus = load_pooled_corpus(&path).expect("corpus loads");
        assert_eq!(corpus.queries.len(), 500);
        // The whole point of pooling: the corpus must be far larger than any
        // single question's answer set, or recall is trivially 1.0.
        assert!(
            corpus.sessions.len() > 500,
            "pooled corpus too small to be a real retrieval task: {}",
            corpus.sessions.len()
        );
        let answers = corpus.queries[0].answer_session_ids.len();
        assert!(answers >= 1 && answers < corpus.sessions.len());
    }

    #[test]
    fn bm25_arm_beats_the_random_baseline_by_a_wide_margin() {
        let path = corpus_path();
        if !path.exists() {
            eprintln!("skipping: LongMemEval corpus not vendored at {path:?}");
            return;
        }
        let corpus = load_pooled_corpus(&path).expect("corpus loads");
        let cutoffs = [1usize, 5, 10, 20];
        let metrics = run_keyword_arm(&corpus, &cutoffs).expect("keyword arm runs");

        let recall_10 = metrics.recall_at_k[&10];
        let baseline_10 = random_baseline_recall(&corpus, 10);
        assert!(
            recall_10 > baseline_10 * 5.0,
            "BM25 recall@10 {recall_10:.4} must clearly beat random {baseline_10:.4}"
        );
        // Monotonic in k, by construction of recall@k.
        assert!(metrics.recall_at_k[&1] <= metrics.recall_at_k[&5]);
        assert!(metrics.recall_at_k[&5] <= recall_10);
        assert!(recall_10 <= metrics.recall_at_k[&20]);

        // Emit the measured numbers as the bead's evidence artifact.
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runs");
        std::fs::create_dir_all(&out).ok();
        std::fs::write(
            out.join("retrieval_bench_bm25.json"),
            serde_json::to_string_pretty(&metrics).expect("metrics serialize"),
        )
        .ok();
        eprintln!(
            "BM25 arm: {} queries over {} sessions | recall@1={:.4} @5={:.4} @10={:.4} @20={:.4} | hit@10={:.4} | random@10={:.4}",
            metrics.queries,
            metrics.corpus_sessions,
            metrics.recall_at_k[&1],
            metrics.recall_at_k[&5],
            recall_10,
            metrics.recall_at_k[&20],
            metrics.hit_at_k[&10],
            baseline_10
        );
    }

    #[derive(serde::Deserialize)]
    struct EmbeddingsFile {
        model: String,
        max_chars: Option<usize>,
        embed_wall_seconds: f64,
        dimensions: usize,
        sessions: BTreeMap<String, Vec<f32>>,
        queries: BTreeMap<String, Vec<f32>>,
    }

    /// Runs the semantic-only and 70/30 hybrid arms with REAL embeddings
    /// produced by `scripts/meta-harness/embed_longmemeval.py`. Skips (does
    /// not fake) when the embeddings artifact is absent.
    #[test]
    fn embedded_arms_measure_and_write_artifacts_when_embeddings_exist() {
        let corpus_file = corpus_path();
        let embeddings_file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("runs/longmemeval_embeddings.json");
        if !corpus_file.exists() || !embeddings_file.exists() {
            eprintln!("skipping: corpus or embeddings artifact not present");
            return;
        }
        let corpus = load_pooled_corpus(&corpus_file).expect("corpus loads");
        let raw = std::fs::read_to_string(&embeddings_file).expect("embeddings read");
        let embeddings: EmbeddingsFile = serde_json::from_str(&raw).expect("embeddings parse");
        let cutoffs = [1usize, 5, 10, 20];

        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runs");
        for (arm, weights, artifact) in [
            (
                "semantic_only",
                HybridWeights {
                    semantic: 1.0,
                    keyword: 0.0,
                },
                "retrieval_bench_semantic.json",
            ),
            (
                "hybrid_70_30",
                HybridWeights {
                    semantic: 0.7,
                    keyword: 0.3,
                },
                "retrieval_bench_hybrid_70_30.json",
            ),
            (
                // The 70/30 result motivates the mirror: BM25 is the strong
                // signal here, so measure a keyword-dominant fusion too.
                "hybrid_30_70",
                HybridWeights {
                    semantic: 0.3,
                    keyword: 0.7,
                },
                "retrieval_bench_hybrid_30_70.json",
            ),
        ] {
            let started = std::time::Instant::now();
            let metrics = run_embedded_arm(
                &corpus,
                &cutoffs,
                weights,
                arm,
                &embeddings.sessions,
                &embeddings.queries,
            )
            .expect("embedded arm runs");
            let retrieval_seconds = started.elapsed().as_secs_f64();
            let baseline_10 = random_baseline_recall(&corpus, 10);
            assert!(
                metrics.recall_at_k[&10] > baseline_10 * 5.0,
                "{arm} recall@10 {:.4} must clearly beat random {baseline_10:.4}",
                metrics.recall_at_k[&10]
            );
            let payload = serde_json::json!({
                "metrics": metrics,
                "embedder": {
                    "model": embeddings.model,
                    "dimensions": embeddings.dimensions,
                    "max_chars": embeddings.max_chars,
                    "embed_wall_seconds": embeddings.embed_wall_seconds,
                },
                "retrieval_wall_seconds": retrieval_seconds,
            });
            std::fs::write(
                out.join(artifact),
                serde_json::to_string_pretty(&payload).expect("payload"),
            )
            .expect("artifact write");
            eprintln!(
                "{arm}: recall@1={:.4} @5={:.4} @10={:.4} @20={:.4} | hit@10={:.4} | retrieval {:.1}s",
                metrics.recall_at_k[&1],
                metrics.recall_at_k[&5],
                metrics.recall_at_k[&10],
                metrics.recall_at_k[&20],
                metrics.hit_at_k[&10],
                retrieval_seconds
            );
        }

        // HSM-II's own fusion primitive on the same channels, at both
        // weightings, so the comparison against min-max is like-for-like.
        for (arm, weights, artifact) in [
            (
                "rrf_70_30",
                [0.7_f64, 0.3_f64],
                "retrieval_bench_rrf_70_30.json",
            ),
            (
                "rrf_30_70",
                [0.3_f64, 0.7_f64],
                "retrieval_bench_rrf_30_70.json",
            ),
        ] {
            let started = std::time::Instant::now();
            let metrics = run_rrf_fusion_arm(
                &corpus,
                &cutoffs,
                &weights,
                arm,
                &embeddings.sessions,
                &embeddings.queries,
            )
            .expect("rrf arm runs");
            let retrieval_seconds = started.elapsed().as_secs_f64();
            let baseline_10 = random_baseline_recall(&corpus, 10);
            assert!(
                metrics.recall_at_k[&10] > baseline_10 * 5.0,
                "{arm} recall@10 {:.4} must clearly beat random {baseline_10:.4}",
                metrics.recall_at_k[&10]
            );
            let payload = serde_json::json!({
                "metrics": metrics,
                "fusion": "hsm_ii_reciprocal_rank_fusion_weighted",
                "weights": { "semantic": weights[0], "keyword": weights[1] },
                "embedder": {
                    "model": embeddings.model,
                    "dimensions": embeddings.dimensions,
                    "max_chars": embeddings.max_chars,
                },
                "retrieval_wall_seconds": retrieval_seconds,
            });
            std::fs::write(
                out.join(artifact),
                serde_json::to_string_pretty(&payload).expect("payload"),
            )
            .expect("artifact write");
            eprintln!(
                "{arm}: recall@1={:.4} @5={:.4} @10={:.4} @20={:.4} | hit@10={:.4} | retrieval {:.1}s",
                metrics.recall_at_k[&1],
                metrics.recall_at_k[&5],
                metrics.recall_at_k[&10],
                metrics.recall_at_k[&20],
                metrics.hit_at_k[&10],
                retrieval_seconds
            );
        }
    }
}
