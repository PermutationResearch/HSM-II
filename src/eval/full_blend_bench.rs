//! Full HSM-II Postgres retrieval-blend benchmark (bead
//! hsm-full-blend-retrieval-ingestion-oe3).
//!
//! The 6-arm pooled-LongMemEval benchmark (`longmemeval_bench`) measured
//! portable retrievers plus the isolated RRF *primitive* on two channels. This
//! arc measures what that deliberately could not: the PRODUCTION blend —
//! `company_memory_hybrid::hybrid_search_memory_debug` with its many-channel
//! weighted RRF (FTS + query expansion, pgvector, recency, temporal, graph
//! centrality) plus minimization-on-ingest — over the identical 500-query /
//! 940-session pooled task, before and after the `/dream` consolidation tick.
//!
//! Method:
//! - The pooled corpus is ingested as `shared`-scope memories under one
//!   dedicated, freshly created eval company (deleted afterwards), through the
//!   canonical `memory_arbitrator::write_memory_tx` surface, so PII
//!   minimization applies exactly as in production.
//! - Stored vectors are the SAME `qwen3-embedding:0.6b` 2000-char-head
//!   embeddings the prior arms used (`runs/longmemeval_embeddings.json`),
//!   injected offline and truncated 1024 → 768 by `normalize_embed_dims`
//!   (Qwen3 MRL) to fit the pgvector column — so the vector channel sees
//!   slightly coarser vectors than the 1024-d in-memory arms did.
//! - Query embeddings go through the production path (live Ollama), which
//!   normalizes to 768 the same way.
//!
//! The run is expensive and touches the operator database, so it is gated:
//! it self-skips unless `HSM_RUN_FULL_BLEND_BENCH` is truthy AND
//! `HSM_COMPANY_OS_DATABASE_URL` connects AND the corpus + embeddings
//! artifacts exist (the sacred-loops convention).

use std::collections::BTreeMap;

use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::company_memory_hybrid::{
    embed_chunks_after_write, hybrid_search_memory_ids_with_options, normalize_embed_dims,
    store_embedding_vec, HybridSearchOptions,
};
use crate::company_os::memory_arbitrator::{write_memory_tx, MemoryWriteRequest};
use crate::company_os::memory_engine::{chunk_overlap_chars, chunk_text, max_chunk_chars};
use crate::company_os::memory_retrieval::{text_for_embedding_l0_l1, RetrievalSurface};
use crate::company_os::memory_summaries::derive_summary_l0_l1;
use crate::eval::longmemeval_bench::{score_arm, BenchCorpus, RetrievalMetrics};

/// Ingests the pooled corpus as shared memories under `company_id`, injecting
/// the provided session embeddings, and returns memory-id → session-id.
///
/// # Errors
///
/// Fails on any insert/embedding write error; partial ingest is fine to leave
/// behind because the caller owns (and deletes) the eval company.
pub async fn ingest_pooled_corpus(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    session_embeddings: &BTreeMap<String, Vec<f32>>,
) -> anyhow::Result<BTreeMap<Uuid, String>> {
    let mut memory_to_session = BTreeMap::new();
    for session in &corpus.sessions {
        let mut request = MemoryWriteRequest {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            title: format!("LongMemEval session {}", session.session_id),
            body: session.text.clone(),
            tags: vec!["longmemeval".into()],
            source: "longmemeval_full_blend_bench".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0: None,
            summary_l1: None,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: Default::default(),
            is_latest: None,
            ingest: None,
        };
        // Transactional insert WITHOUT the fire-and-forget embed spawn: the
        // artifact embeddings must stay authoritative for comparability with
        // the prior arms, not be raced by a live re-embedding of the row.
        let mut tx = pool.begin().await?;
        let memory_id = write_memory_tx(&mut tx, &mut request).await?;
        tx.commit().await?;
        let embedding = session_embeddings
            .get(&session.session_id)
            .ok_or_else(|| anyhow::anyhow!("missing embedding for {}", session.session_id))?;
        store_embedding_vec(pool, memory_id, &normalize_embed_dims(embedding.clone())).await?;

        // The blend's FTS channel is CHUNK-based (memory_chunks joined to the
        // entry) — an entry without chunks is invisible to it. Mirror the
        // memory_engine ingest: one artifact row, production character
        // chunking, per-chunk derived summaries, and live chunk embeddings of
        // the production L0L1 embed source.
        let title = request.title.clone();
        let artifact_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO memory_artifacts
                   (company_id, memory_id, media_type, source_type, source_uri, title,
                    extraction_status)
               VALUES ($1, $2, 'text/plain', 'benchmark', $3, $4, 'indexed')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(memory_id)
        // The source-dedupe unique index keys on (source_type, source_uri,
        // checksum); each session is its own source.
        .bind(format!("longmemeval://session/{}", session.session_id))
        .bind(&title)
        .fetch_one(pool)
        .await?;
        let mut chunk_embed_sources: Vec<(Uuid, String)> = Vec::new();
        let pieces = chunk_text(&session.text, max_chunk_chars(), chunk_overlap_chars());
        for (index, (start_offset, end_offset, text)) in pieces.into_iter().enumerate() {
            let text = text.trim().to_owned();
            if text.is_empty() {
                continue;
            }
            let (chunk_l0, chunk_l1) = derive_summary_l0_l1(&title, &text);
            let chunk_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO memory_chunks
                       (company_id, artifact_id, memory_id, chunk_index, text,
                        summary_l0, summary_l1, modality, start_offset, end_offset)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, 'text', $8, $9)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(artifact_id)
            .bind(memory_id)
            .bind(i32::try_from(index).unwrap_or(i32::MAX))
            .bind(&text)
            .bind(&chunk_l0)
            .bind(&chunk_l1)
            .bind(i32::try_from(start_offset).ok())
            .bind(i32::try_from(end_offset).ok())
            .fetch_one(pool)
            .await?;
            let embed_source = match RetrievalSurface::from_param_and_env(None) {
                RetrievalSurface::L0L1 => {
                    text_for_embedding_l0_l1(&title, chunk_l0.as_deref(), chunk_l1.as_deref())
                }
                RetrievalSurface::Full => text.chars().take(6_000).collect(),
            };
            chunk_embed_sources.push((chunk_id, embed_source));
        }
        embed_chunks_after_write(pool.clone(), chunk_embed_sources).await;
        memory_to_session.insert(memory_id, session.session_id.clone());
    }
    Ok(memory_to_session)
}

/// Runs every query through the production blend and returns
/// question-id → ranked session ids (unknown memory ids are skipped).
///
/// # Errors
///
/// Fails when the blend query itself fails; an empty result set is a valid
/// (bad) ranking, not an error.
pub async fn rank_all_queries(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    memory_to_session: &BTreeMap<Uuid, String>,
    limit: usize,
) -> anyhow::Result<BTreeMap<String, Vec<String>>> {
    let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
    options.limit = limit;
    let mut rankings = BTreeMap::new();
    for query in &corpus.queries {
        let (ids, _meta) =
            hybrid_search_memory_ids_with_options(pool, company_id, &query.question, &options)
                .await?;
        let sessions: Vec<String> = ids
            .iter()
            .filter_map(|id| memory_to_session.get(id).cloned())
            .collect();
        rankings.insert(query.question_id.clone(), sessions);
    }
    Ok(rankings)
}

/// Scores precomputed rankings with the exact scorer the 6 arms used.
///
/// # Errors
///
/// Propagates only scorer errors (none in practice — rankings are total).
pub fn score_rankings(
    corpus: &BenchCorpus,
    arm: &str,
    cutoffs: &[usize],
    rankings: &BTreeMap<String, Vec<String>>,
) -> anyhow::Result<RetrievalMetrics> {
    score_arm(corpus, cutoffs, arm, |query, _max_k| {
        Ok(rankings
            .get(&query.question_id)
            .cloned()
            .unwrap_or_default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::intelligence_operator::dream_routing_tick;
    use serde_json::json;

    fn truthy_env(name: &str) -> bool {
        std::env::var(name)
            .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
            .unwrap_or(false)
    }

    #[derive(serde::Deserialize)]
    struct EmbeddingsFile {
        model: String,
        dimensions: usize,
        sessions: BTreeMap<String, Vec<f32>>,
        #[serde(default)]
        queries: BTreeMap<String, Vec<f32>>,
    }

    fn pgvector_literal(embedding: &[f32]) -> String {
        let values = embedding
            .iter()
            .map(|v| format!("{v}"))
            .collect::<Vec<_>>()
            .join(",");
        format!("[{values}]")
    }

    /// Channel-level diagnostic on a small sample: which channels the blend
    /// reports, and where an answer session ranks. Gated separately so the
    /// expensive full run and this probe can be driven independently.
    #[tokio::test]
    async fn probe_blend_channels_on_small_sample() {
        if !truthy_env("HSM_RUN_FULL_BLEND_PROBE") {
            eprintln!("skipping: HSM_RUN_FULL_BLEND_PROBE not set");
            return;
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let corpus = crate::eval::longmemeval_bench::load_pooled_corpus(
            &root.join("external/LongMemEval/data/longmemeval_oracle.json"),
        )
        .expect("pooled corpus loads");
        let embeddings: EmbeddingsFile = serde_json::from_str(
            &std::fs::read_to_string(root.join("runs/longmemeval_embeddings.json")).unwrap(),
        )
        .expect("embeddings artifact parses");
        let url = std::env::var("HSM_COMPANY_OS_DATABASE_URL").expect("db url");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await
            .expect("database connects");

        // Three queries plus every session needed to answer them, padded with
        // distractors to ~25 sessions.
        let queries: Vec<_> = corpus.queries.iter().take(3).cloned().collect();
        let mut wanted: std::collections::BTreeSet<String> = queries
            .iter()
            .flat_map(|q| q.answer_session_ids.iter().cloned())
            .collect();
        for session in &corpus.sessions {
            if wanted.len() >= 25 {
                break;
            }
            wanted.insert(session.session_id.clone());
        }
        let sample = crate::eval::longmemeval_bench::BenchCorpus {
            sessions: corpus
                .sessions
                .iter()
                .filter(|s| wanted.contains(&s.session_id))
                .cloned()
                .collect(),
            queries,
        };

        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'LongMemEval probe', '/tmp/longmemeval-probe', '{}')
               RETURNING id"#,
        )
        .bind(format!("longmemeval-probe-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .expect("probe company");

        let result = async {
            let memory_to_session =
                ingest_pooled_corpus(&pool, company_id, &sample, &embeddings.sessions).await?;

            // Vector-channel ground truth without Ollama: stored-vector
            // coverage, two stored vectors' prefixes, and the raw pgvector
            // ranking for two DIFFERENT artifact query vectors. Identical
            // top-5 for different queries means degenerate stored vectors.
            let (entries, with_vec): (i64, i64) = sqlx::query_as(
                "SELECT COUNT(*), COUNT(embedding_vec) FROM company_memory_entries WHERE company_id = $1",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await?;
            eprintln!("\nVECTOR GROUND TRUTH: entries={entries} with_embedding={with_vec}");
            let prefixes: Vec<(String,)> = sqlx::query_as(
                "SELECT LEFT(embedding_vec::text, 48) FROM company_memory_entries
                  WHERE company_id = $1 AND embedding_vec IS NOT NULL ORDER BY id LIMIT 2",
            )
            .bind(company_id)
            .fetch_all(&pool)
            .await?;
            for (prefix,) in &prefixes {
                eprintln!("  stored vector prefix: {prefix}…");
            }
            for query in sample.queries.iter().take(2) {
                let Some(query_vec) = embeddings.queries.get(&query.question_id) else {
                    eprintln!("  (no artifact vector for {})", query.question_id);
                    continue;
                };
                let normalized =
                    crate::company_os::company_memory_hybrid::normalize_embed_dims(query_vec.clone());
                let top: Vec<(Uuid, f64)> = sqlx::query_as(
                    "SELECT id, (embedding_vec <=> $2::vector)::float8 FROM company_memory_entries
                      WHERE company_id = $1 AND embedding_vec IS NOT NULL
                      ORDER BY embedding_vec <=> $2::vector ASC LIMIT 5",
                )
                .bind(company_id)
                .bind(pgvector_literal(&normalized))
                .fetch_all(&pool)
                .await?;
                eprintln!("  raw pgvector top-5 for {}:", query.question_id);
                for (id, distance) in top {
                    let session = memory_to_session.get(&id).cloned().unwrap_or_default();
                    let is_answer = query.answer_session_ids.contains(&session);
                    eprintln!(
                        "    {session} distance={distance:.4}{}",
                        if is_answer { "  <-- ANSWER" } else { "" }
                    );
                }
            }

            // Does the LIVE query-embed path agree with the artifact vectors?
            let client = reqwest::Client::new();
            for query in sample.queries.iter().take(2) {
                let live =
                    crate::company_os::company_memory_hybrid::ollama_embed_text(&client, &query.question)
                        .await;
                match (live, embeddings.queries.get(&query.question_id)) {
                    (Ok(live), Some(artifact)) => {
                        let artifact =
                            crate::company_os::company_memory_hybrid::normalize_embed_dims(
                                artifact.clone(),
                            );
                        let dot: f64 = live
                            .iter()
                            .zip(&artifact)
                            .map(|(a, b)| f64::from(*a) * f64::from(*b))
                            .sum();
                        let na: f64 = live.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt();
                        let nb: f64 = artifact
                            .iter()
                            .map(|v| f64::from(*v).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        eprintln!(
                            "LIVE EMBED {}: dims={} cos(live, artifact)={:.4}",
                            query.question_id,
                            live.len(),
                            dot / (na * nb),
                        );
                    }
                    (Err(error), _) => eprintln!("LIVE EMBED {} FAILED: {error}", query.question_id),
                    (_, None) => eprintln!("LIVE EMBED {}: no artifact vector", query.question_id),
                }
            }

            let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
            options.limit = 25;
            for query in &sample.queries {
                let (matches, meta) =
                    crate::company_os::company_memory_hybrid::hybrid_search_memory_debug(
                        &pool,
                        company_id,
                        &query.question,
                        &options,
                    )
                    .await?;
                eprintln!(
                    "\nQUERY: {} | answers={:?}\n  meta: path={} surface={} channels={:?} expansion={}",
                    query.question,
                    query.answer_session_ids,
                    meta.retrieval_path,
                    meta.retrieval_surface,
                    meta.channels,
                    meta.expansion_terms,
                );
                for (rank, m) in matches.iter().take(10).enumerate() {
                    let session = memory_to_session.get(&m.id).cloned().unwrap_or_default();
                    let is_answer = query.answer_session_ids.contains(&session);
                    eprintln!(
                        "  #{rank} {} via={:?}{}",
                        session,
                        m.matched_via,
                        if is_answer { "  <-- ANSWER" } else { "" }
                    );
                }
            }

            // Second pass: isolate the vector channel through the REAL blend
            // path by zeroing the time-channel weights (env knobs; this gated
            // probe runs alone, so process-global env is safe to set here).
            std::env::set_var("HSM_MEMORY_RRF_WEIGHT_RECENCY", "0");
            std::env::set_var("HSM_MEMORY_RRF_WEIGHT_TEMPORAL", "0");
            eprintln!("\n== SECOND PASS: recency/temporal weights zeroed ==");
            for query in &sample.queries {
                let (matches, _meta) =
                    crate::company_os::company_memory_hybrid::hybrid_search_memory_debug(
                        &pool,
                        company_id,
                        &query.question,
                        &options,
                    )
                    .await?;
                eprintln!("QUERY: {}", query.question);
                for (rank, m) in matches.iter().take(5).enumerate() {
                    let session = memory_to_session.get(&m.id).cloned().unwrap_or_default();
                    let is_answer = query.answer_session_ids.contains(&session);
                    eprintln!(
                        "  #{rank} {}{}",
                        session,
                        if is_answer { "  <-- ANSWER" } else { "" }
                    );
                }
            }
            std::env::remove_var("HSM_MEMORY_RRF_WEIGHT_RECENCY");
            std::env::remove_var("HSM_MEMORY_RRF_WEIGHT_TEMPORAL");
            anyhow::Ok(())
        }
        .await;
        sqlx::query("DELETE FROM companies WHERE id = $1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("probe cleanup");
        result.expect("probe run");
    }

    /// The oe3 measurement. Gated (see module docs); writes
    /// `runs/retrieval_bench_full_blend.json` alongside the 6 arms and cleans
    /// up its eval company afterwards.
    #[tokio::test]
    async fn full_blend_and_post_dream_arms_measure_against_live_postgres() {
        if !truthy_env("HSM_RUN_FULL_BLEND_BENCH") {
            eprintln!("skipping: HSM_RUN_FULL_BLEND_BENCH not set");
            return;
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let corpus_path = root.join("external/LongMemEval/data/longmemeval_oracle.json");
        let embeddings_path = root.join("runs/longmemeval_embeddings.json");
        if !corpus_path.exists() || !embeddings_path.exists() {
            eprintln!("skipping: corpus or embeddings artifact missing");
            return;
        }
        let Ok(url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") else {
            eprintln!("skipping: HSM_COMPANY_OS_DATABASE_URL not set");
            return;
        };
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(8)
            .connect(&url)
            .await
            .expect("database connects");

        let corpus = crate::eval::longmemeval_bench::load_pooled_corpus(&corpus_path)
            .expect("pooled corpus loads");
        let embeddings: EmbeddingsFile =
            serde_json::from_str(&std::fs::read_to_string(&embeddings_path).unwrap())
                .expect("embeddings artifact parses");

        // Dedicated tenant so ingest, retrieval, and cleanup stay isolated.
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'LongMemEval full-blend eval', '/tmp/longmemeval-eval', '{}')
               RETURNING id"#,
        )
        .bind(format!("longmemeval-eval-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .expect("eval company");

        let result = async {
            let ingest_started = std::time::Instant::now();
            let memory_to_session =
                ingest_pooled_corpus(&pool, company_id, &corpus, &embeddings.sessions).await?;
            let ingest_wall = ingest_started.elapsed().as_secs_f64();

            let cutoffs = [1usize, 5, 10, 20];
            let retrieval_started = std::time::Instant::now();
            let rankings =
                rank_all_queries(&pool, company_id, &corpus, &memory_to_session, 200).await?;
            let retrieval_wall = retrieval_started.elapsed().as_secs_f64();
            let metrics = score_rankings(&corpus, "full_blend", &cutoffs, &rankings)?;

            // The scheduled consolidation pass, invoked directly, then the
            // identical measurement again.
            dream_routing_tick(&pool).await?;
            let post_started = std::time::Instant::now();
            let post_rankings =
                rank_all_queries(&pool, company_id, &corpus, &memory_to_session, 200).await?;
            let post_wall = post_started.elapsed().as_secs_f64();
            let post_metrics =
                score_rankings(&corpus, "full_blend_post_dream", &cutoffs, &post_rankings)?;

            let artifact = json!({
                "metrics": metrics,
                "post_dream_metrics": post_metrics,
                "embedder": {
                    "model": embeddings.model,
                    "source_dimensions": embeddings.dimensions,
                    "stored_dimensions": 768,
                    "note": "artifact embeddings injected offline, MRL-truncated 1024->768; query embeddings via live production path",
                },
                "ingest_wall_seconds": ingest_wall,
                "retrieval_wall_seconds": retrieval_wall,
                "post_dream_retrieval_wall_seconds": post_wall,
                "blend": "company_memory_hybrid::hybrid_search_memory_debug (FTS+expansion, pgvector, recency, temporal, graph centrality; weighted RRF)",
            });
            std::fs::write(
                root.join("runs/retrieval_bench_full_blend.json"),
                serde_json::to_string_pretty(&artifact).unwrap(),
            )?;
            eprintln!(
                "full_blend recall@10={:.4} hit@10={:.4} wall={:.1}s | post_dream recall@10={:.4} hit@10={:.4}",
                metrics.recall_at_k[&10],
                metrics.hit_at_k[&10],
                retrieval_wall,
                post_metrics.recall_at_k[&10],
                post_metrics.hit_at_k[&10],
            );
            anyhow::Ok(())
        }
        .await;

        // Cleanup before asserting, so a failed run does not strand 940
        // memories in the operator database.
        sqlx::query("DELETE FROM companies WHERE id = $1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("eval company cleanup");
        result.expect("full-blend benchmark run");
    }
}
