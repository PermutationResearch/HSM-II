//! Full HSM-II Postgres retrieval-blend benchmark (bead
//! hsm-full-blend-retrieval-ingestion-oe3).
//!
//! The 6-arm pooled-LongMemEval benchmark (`longmemeval_bench`) measured
//! portable retrievers plus the isolated RRF *primitive* on two channels. This
//! arc measures what that deliberately could not: the PRODUCTION adaptive
//! retrieval path over the identical 500-query / 940-session pooled task. It
//! records forced exact, forced semantic, and classifier-selected auto routes
//! separately so a noisy route cannot hide an exact/factual regression.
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
//! - Recorded query embeddings are injected through the production fusion
//!   path and normalized to 768 the same way. This keeps the benchmark about
//!   retrieval/routing rather than live embedder availability or drift.
//!
//! The run is expensive and touches the operator database, so it is gated:
//! it self-skips unless `HSM_RUN_FULL_BLEND_BENCH` is truthy AND
//! `HSM_COMPANY_OS_DATABASE_URL` connects AND the corpus + embeddings
//! artifacts exist (the sacred-loops convention).

use std::collections::BTreeMap;

use futures::{stream, StreamExt, TryStreamExt};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::adaptive_retrieval::RetrievalIntent;
use crate::company_os::company_memory_hybrid::{
    hybrid_search_memory_ids_with_options, load_chunk_embedding_source,
    load_entry_embedding_source, store_chunk_embedding_if_current,
    store_entry_embedding_if_current, HybridSearchOptions,
};
use crate::company_os::memory_arbitrator::{
    rollback_and_persist_memory_denial, write_memory_tx, MemoryWriteRequest, MemoryWriteTxOutcome,
};
use crate::company_os::memory_engine::{chunk_overlap_chars, chunk_text, max_chunk_chars};
use crate::company_os::memory_retrieval::RetrievalSurface;
use crate::company_os::memory_summaries::derive_summary_l0_l1;
use crate::company_os::work_package_governance::redact_secret_text;
use crate::eval::longmemeval_bench::{
    score_arm, BenchCorpus, BenchQuery, BenchSession, RetrievalMetrics,
};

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
    ingest_pooled_corpus_inner(pool, company_id, corpus, session_embeddings, false).await
}

/// Seed public synthetic data directly in the dedicated DYLAN evaluation database.
///
/// # Errors
/// Returns an error outside the temporary evaluation cluster or on any database failure.
#[cfg(feature = "dylan-eval")]
pub async fn ingest_dylan_fixture(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    session_embeddings: &BTreeMap<String, Vec<f32>>,
) -> anyhow::Result<BTreeMap<Uuid, String>> {
    let (database, data_dir): (String, String) =
        sqlx::query_as("SELECT current_database(), current_setting('data_directory')")
            .fetch_one(pool)
            .await?;
    anyhow::ensure!(
        database == "dylan_eval" && data_dir.starts_with("/private/tmp/company-os-dylan-eval-"),
        "refusing synthetic fixture writes outside the temporary evaluation database"
    );
    ingest_pooled_corpus_inner(pool, company_id, corpus, session_embeddings, true).await
}

async fn ingest_pooled_corpus_inner(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    session_embeddings: &BTreeMap<String, Vec<f32>>,
    synthetic_fixture: bool,
) -> anyhow::Result<BTreeMap<Uuid, String>> {
    let mut memory_to_session = BTreeMap::new();
    for session in &corpus.sessions {
        let mut request = MemoryWriteRequest {
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            project_id: None,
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
            entity_type: Some("longmemeval_session".into()),
            entity_id: Some(session.session_id.clone()),
            provenance: Default::default(),
            admission: crate::company_os::memory_arbitrator::MemoryWriteAdmission::RequireReview,
            is_latest: None,
            ingest: None,
            supersession: None,
        };
        // Transactional insert WITHOUT the fire-and-forget embed spawn: the
        // artifact embeddings must stay authoritative for comparability with
        // the prior arms, not be raced by a live re-embedding of the row.
        let memory_id = if synthetic_fixture {
            sqlx::query_scalar(
                "INSERT INTO company_memory_entries (company_id, scope, title, body, tags, source, kind, entity_type, entity_id) VALUES ($1, 'shared', $2, $3, $4, $5, 'general', 'longmemeval_session', $6) RETURNING id",
            )
            .bind(company_id)
            .bind(&request.title)
            .bind(&request.body)
            .bind(&request.tags)
            .bind(&request.source)
            .bind(&session.session_id)
            .fetch_one(pool)
            .await?
        } else {
            let mut tx = pool.begin().await?;
            let memory_id = match write_memory_tx(&mut tx, &mut request).await? {
                MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
                MemoryWriteTxOutcome::Denied { denial } => {
                    let denial_error = denial.error();
                    rollback_and_persist_memory_denial(pool, tx, denial).await?;
                    return Err(denial_error.into());
                }
            };
            tx.commit().await?;
            memory_id
        };
        let embedding = session_embeddings
            .get(&session.session_id)
            .ok_or_else(|| anyhow::anyhow!("missing embedding for {}", session.session_id))?;
        let source = load_entry_embedding_source(pool, memory_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("new memory disappeared before embedding"))?;
        anyhow::ensure!(
            store_entry_embedding_if_current(
                pool,
                memory_id,
                &source,
                RetrievalSurface::Full,
                embedding
            )
            .await?,
            "memory source changed before embedding"
        );

        // The blend's FTS channel is CHUNK-based (memory_chunks joined to the
        // entry) — an entry without chunks is invisible to it. Mirror the
        // memory_engine ingest: one artifact row, production character
        // chunking and per-chunk derived summaries. The benchmark's recorded
        // session vector is attached below for arm-to-arm comparability.
        let title = request.title.clone();
        let full_artifact_text = redact_secret_text(&session.text);
        let artifact_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO memory_artifacts
                   (company_id, memory_id, media_type, source_type, source_uri, title,
                    extraction_status, extracted_text)
               VALUES ($1, $2, 'text/plain', 'benchmark', $3, $4, 'indexed', $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(memory_id)
        // The source-dedupe unique index keys on (source_type, source_uri,
        // checksum); each session is its own source.
        .bind(format!("longmemeval://session/{}", session.session_id))
        .bind(&title)
        .bind(&full_artifact_text)
        .fetch_one(pool)
        .await?;
        sqlx::query("UPDATE company_memory_entries SET primary_artifact_id = $2 WHERE id = $1")
            .bind(memory_id)
            .bind(artifact_id)
            .execute(pool)
            .await?;
        let pieces = chunk_text(
            &full_artifact_text,
            max_chunk_chars(),
            chunk_overlap_chars(),
        );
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
            // The pooled artifact is the comparison authority. Reuse its session
            // embedding on each production chunk so this benchmark measures the
            // SQL/fusion route rather than spending ~34 minutes regenerating a
            // different embedding corpus through the live service.
            let source = load_chunk_embedding_source(pool, chunk_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("new chunk disappeared before embedding"))?;
            anyhow::ensure!(
                store_chunk_embedding_if_current(pool, chunk_id, &source, embedding).await?,
                "chunk source changed before embedding"
            );
        }
        memory_to_session.insert(memory_id, session.session_id.clone());
    }
    Ok(memory_to_session)
}

#[derive(Debug, Serialize)]
pub struct DenseRouteDiagnostics {
    pub query_id: String,
    pub query_dimensions: usize,
    pub stored_entry_count: i64,
    pub stored_entry_min_dimensions: Option<i32>,
    pub stored_entry_max_dimensions: Option<i32>,
    pub scored_candidate_count: usize,
    pub source: String,
    pub scored_dimensions: Option<usize>,
}

/// Evaluates benchmark gates at the same four-decimal precision used by the
/// published metrics and acceptance thresholds.
#[must_use]
pub fn meets_reported_threshold(value: f64, threshold: f64) -> bool {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    rounded >= threshold
}

/// Probes one forced-semantic query after benchmark ingestion so the artifact
/// proves which dense source, dimensionality, and corpus size production used.
pub async fn dense_route_diagnostics(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    query_embeddings: &BTreeMap<String, Vec<f32>>,
) -> anyhow::Result<DenseRouteDiagnostics> {
    let query = corpus
        .queries
        .first()
        .ok_or_else(|| anyhow::anyhow!("pooled corpus has no queries"))?;
    let query_embedding = query_embeddings
        .get(&query.question_id)
        .ok_or_else(|| anyhow::anyhow!("missing query embedding for {}", query.question_id))?;
    let (stored_entry_count, stored_entry_min_dimensions, stored_entry_max_dimensions): (
        i64,
        Option<i32>,
        Option<i32>,
    ) = sqlx::query_as(
        r#"SELECT COUNT(*)::bigint,
                  MIN(jsonb_array_length(embedding_json)),
                  MAX(jsonb_array_length(embedding_json))
           FROM company_memory_entries
           WHERE company_id = $1 AND embedding_json IS NOT NULL"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;

    let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
    options.limit = 20;
    options.intent_override = Some(RetrievalIntent::Semantic);
    options.query_embedding = Some(query_embedding.clone());
    let (_ids, meta) =
        hybrid_search_memory_ids_with_options(pool, company_id, &query.question, &options).await?;

    Ok(DenseRouteDiagnostics {
        query_id: query.question_id.clone(),
        query_dimensions: query_embedding.len(),
        stored_entry_count,
        stored_entry_min_dimensions,
        stored_entry_max_dimensions,
        scored_candidate_count: meta.candidate_counts.get("dense").copied().unwrap_or(0),
        source: meta.dense_source.to_string(),
        scored_dimensions: meta.dense_dimensions,
    })
}

/// Reconstructs the benchmark corpus from canonically stored entry text so a
/// diagnostic reference arm can isolate write-time transformation and field
/// composition from production retrieval logic.
pub async fn ingested_corpus_text_variant(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    memory_to_session: &BTreeMap<Uuid, String>,
    include_title: bool,
    include_summaries: bool,
) -> anyhow::Result<BenchCorpus> {
    let rows: Vec<(Uuid, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        r#"SELECT id, title, body, summary_l1, summary_l0
           FROM company_memory_entries
           WHERE company_id = $1
           ORDER BY id"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut stored_text = BTreeMap::new();
    for (memory_id, title, body, summary_l1, summary_l0) in rows {
        let session_id = memory_to_session
            .get(&memory_id)
            .ok_or_else(|| anyhow::anyhow!("stored memory {memory_id} lacks session mapping"))?;
        let mut fields = Vec::new();
        if include_title {
            fields.push(title);
        }
        fields.push(body);
        if include_summaries {
            fields.extend(summary_l1);
            fields.extend(summary_l0);
        }
        stored_text.insert(session_id.clone(), fields.join(" "));
    }
    let sessions = corpus
        .sessions
        .iter()
        .map(|session| {
            Ok(BenchSession {
                session_id: session.session_id.clone(),
                text: stored_text
                    .get(&session.session_id)
                    .cloned()
                    .ok_or_else(|| {
                        anyhow::anyhow!("missing stored text for session {}", session.session_id)
                    })?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(BenchCorpus {
        sessions,
        queries: corpus.queries.clone(),
    })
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
    rank_all_queries_for_route(
        pool,
        company_id,
        corpus,
        memory_to_session,
        limit,
        None,
        None,
    )
    .await
}

pub async fn rank_all_queries_for_route(
    pool: &PgPool,
    company_id: Uuid,
    corpus: &BenchCorpus,
    memory_to_session: &BTreeMap<Uuid, String>,
    limit: usize,
    intent_override: Option<RetrievalIntent>,
    query_embeddings: Option<&BTreeMap<String, Vec<f32>>>,
) -> anyhow::Result<BTreeMap<String, Vec<String>>> {
    let concurrency = std::env::var("HSM_FULL_BLEND_QUERY_CONCURRENCY")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 16);
    let rankings: Vec<(String, Vec<String>)> =
        stream::iter(corpus.queries.iter().map(|query| async move {
            let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
            options.limit = limit;
            options.intent_override = intent_override;
            options.query_embedding = query_embeddings
                .and_then(|embeddings| embeddings.get(&query.question_id))
                .cloned();
            let (ids, _meta) =
                hybrid_search_memory_ids_with_options(pool, company_id, &query.question, &options)
                    .await?;
            let sessions = ids
                .iter()
                .filter_map(|id| memory_to_session.get(id).cloned())
                .collect();
            Ok::<_, anyhow::Error>((query.question_id.clone(), sessions))
        }))
        .buffer_unordered(concurrency)
        .try_collect()
        .await?;
    Ok(rankings.into_iter().collect())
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

/// Auto-route floors. Ratchets: raise them when a router change measures
/// higher on the recorded artifact, never lower them without a recorded
/// reason. History: 2026-08-04 (policy v1) recall@10 0.6009 / hit@10 0.6820;
/// 2026-09-06 (policy v2, time channels gated behind explicit filters)
/// recall@10 0.7399 / hit@10 0.8440, confirmation run 0.7394 / 0.8440.
///
/// The floors sit one query-swing (1/500 = 0.0020) below the recorded
/// values: the auto partition contains one `global_synthesis` question whose
/// community-summary ranking is not reproducible run to run (0.50 then 0.25
/// recall@10), while every other route reproduces exactly. A real router
/// regression is an order of magnitude larger than that tolerance.
pub const AUTO_RECALL_AT_10_FLOOR: f64 = 0.7379;
pub const AUTO_HIT_AT_10_FLOOR: f64 = 0.8420;

/// How the production classifier routed one benchmark question with no
/// override and no explicit bitemporal filter, i.e. exactly what the auto arm
/// executes. Recorded per question so a routing regression is attributable
/// to a rule instead of hiding inside the aggregate.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AutoRouteTrace {
    pub question_id: String,
    pub intent: String,
    pub lexical_mode: String,
    pub matched_signals: Vec<String>,
    pub enabled_channels: Vec<String>,
    pub skipped_channel_reasons: BTreeMap<String, String>,
}

fn snake_case_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Routes every corpus question through the production auto plan without
/// touching the database.
#[must_use]
pub fn auto_route_traces(corpus: &BenchCorpus) -> Vec<AutoRouteTrace> {
    corpus
        .queries
        .iter()
        .map(|query| {
            let options = HybridSearchOptions::for_scope("shared", Uuid::nil());
            let plan = options.adaptive_plan(&query.question);
            let mut enabled_channels = Vec::new();
            let mut skipped_channel_reasons = BTreeMap::new();
            for decision in &plan.channels {
                let name = snake_case_name(&decision.channel);
                if decision.enabled {
                    enabled_channels.push(name);
                } else {
                    skipped_channel_reasons.insert(name, decision.reason_code.clone());
                }
            }
            AutoRouteTrace {
                question_id: query.question_id.clone(),
                intent: plan.primary_intent.as_str().to_string(),
                lexical_mode: snake_case_name(&plan.lexical_mode),
                matched_signals: plan.classifier.matched_signals.clone(),
                enabled_channels,
                skipped_channel_reasons,
            }
        })
        .collect()
}

/// Counts questions per auto-selected intent.
#[must_use]
pub fn route_distribution(traces: &[AutoRouteTrace]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for trace in traces {
        *counts.entry(trace.intent.clone()).or_insert(0) += 1;
    }
    counts
}

/// Scores `rankings` separately for each auto-selected intent so the
/// aggregate auto metric cannot hide which route regressed. Each entry is
/// scored over only the questions that route received.
///
/// # Errors
///
/// Propagates scoring failures from the per-route slices.
pub fn score_rankings_by_route(
    corpus: &BenchCorpus,
    arm: &str,
    cutoffs: &[usize],
    rankings: &BTreeMap<String, Vec<String>>,
    traces: &[AutoRouteTrace],
) -> anyhow::Result<BTreeMap<String, RetrievalMetrics>> {
    let intent_of: BTreeMap<&str, &str> = traces
        .iter()
        .map(|trace| (trace.question_id.as_str(), trace.intent.as_str()))
        .collect();
    let mut by_route: BTreeMap<String, Vec<BenchQuery>> = BTreeMap::new();
    for query in &corpus.queries {
        let Some(intent) = intent_of.get(query.question_id.as_str()) else {
            continue;
        };
        by_route
            .entry((*intent).to_string())
            .or_default()
            .push(query.clone());
    }
    let mut metrics = BTreeMap::new();
    for (intent, queries) in by_route {
        let slice = BenchCorpus {
            sessions: corpus.sessions.clone(),
            queries,
        };
        let scored = score_rankings(&slice, &format!("{arm}:{intent}"), cutoffs, rankings)?;
        metrics.insert(intent, scored);
    }
    Ok(metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn reported_threshold_uses_published_four_decimal_precision() {
        assert!(meets_reported_threshold(0.7516666666666667, 0.7517));
        assert!(!meets_reported_threshold(0.75164, 0.7517));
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

    /// Gated production measurement (see module docs). Writes
    /// `runs/retrieval_bench_full_blend.json` and cleans up its isolated eval
    /// company before asserting any threshold failure.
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
            let exact_started = std::time::Instant::now();
            let exact_rankings = rank_all_queries_for_route(
                &pool,
                company_id,
                &corpus,
                &memory_to_session,
                20,
                Some(RetrievalIntent::ExactFactual),
                None,
            )
            .await?;
            let exact_wall = exact_started.elapsed().as_secs_f64();
            let exact_metrics =
                score_rankings(&corpus, "postgres_exact_lexical", &cutoffs, &exact_rankings)?;

            if truthy_env("HSM_FULL_BLEND_EXACT_ONLY") {
                let artifact = json!({
                    "exact_metrics": exact_metrics,
                    "ingest_wall_seconds": ingest_wall,
                    "exact_retrieval_wall_seconds": exact_wall,
                    "diagnostic_mode": "exact_only",
                });
                std::fs::write(
                    root.join("runs/retrieval_bench_full_blend.json"),
                    serde_json::to_string_pretty(&artifact).unwrap(),
                )?;
                eprintln!(
                    "exact recall@10={:.4} hit@10={:.4} wall={:.1}s",
                    exact_metrics.recall_at_k[&10], exact_metrics.hit_at_k[&10], exact_wall,
                );
                anyhow::ensure!(
                    meets_reported_threshold(exact_metrics.recall_at_k[&10], 0.7315),
                    "exact recall@10 {:.4} is below BM25 baseline 0.7315",
                    exact_metrics.recall_at_k[&10]
                );
                anyhow::ensure!(
                    meets_reported_threshold(exact_metrics.hit_at_k[&10], 0.8360),
                    "exact hit@10 {:.4} is below BM25 baseline 0.8360",
                    exact_metrics.hit_at_k[&10]
                );
                return anyhow::Ok(());
            }

            let dense_diagnostics =
                dense_route_diagnostics(&pool, company_id, &corpus, &embeddings.queries).await?;

            let semantic_started = std::time::Instant::now();
            let semantic_rankings = rank_all_queries_for_route(
                &pool,
                company_id,
                &corpus,
                &memory_to_session,
                20,
                Some(RetrievalIntent::Semantic),
                Some(&embeddings.queries),
            )
            .await?;
            let semantic_wall = semantic_started.elapsed().as_secs_f64();
            let semantic_metrics = score_rankings(
                &corpus,
                "postgres_semantic_min_max",
                &cutoffs,
                &semantic_rankings,
            )?;

            let auto_started = std::time::Instant::now();
            let auto_rankings = rank_all_queries_for_route(
                &pool,
                company_id,
                &corpus,
                &memory_to_session,
                20,
                None,
                Some(&embeddings.queries),
            )
            .await?;
            let auto_wall = auto_started.elapsed().as_secs_f64();
            let auto_metrics =
                score_rankings(&corpus, "postgres_adaptive_auto", &cutoffs, &auto_rankings)?;

            let artifact = json!({
                "exact_metrics": exact_metrics,
                "semantic_metrics": semantic_metrics,
                "auto_metrics": auto_metrics,
                "embedder": {
                    "model": embeddings.model,
                    "source_dimensions": embeddings.dimensions,
                    "stored_dimensions": 768,
                    "note": "full embeddings retained for bounded exact fusion; 768-d MRL vectors retained for pgvector ANN",
                },
                "dense_route_diagnostics": dense_diagnostics,
                "ingest_wall_seconds": ingest_wall,
                "exact_retrieval_wall_seconds": exact_wall,
                "semantic_retrieval_wall_seconds": semantic_wall,
                "auto_retrieval_wall_seconds": auto_wall,
                "blend": "company_memory_hybrid::hybrid_search_memory_debug explicit exact, explicit semantic, and adaptive auto routes",
            });
            std::fs::write(
                root.join("runs/retrieval_bench_full_blend.json"),
                serde_json::to_string_pretty(&artifact).unwrap(),
            )?;
            eprintln!(
                "exact recall@10={:.4} hit@10={:.4} wall={:.1}s | semantic recall@10={:.4} hit@10={:.4} wall={:.1}s | auto recall@10={:.4} hit@10={:.4} wall={:.1}s",
                exact_metrics.recall_at_k[&10],
                exact_metrics.hit_at_k[&10],
                exact_wall,
                semantic_metrics.recall_at_k[&10],
                semantic_metrics.hit_at_k[&10],
                semantic_wall,
                auto_metrics.recall_at_k[&10],
                auto_metrics.hit_at_k[&10],
                auto_wall,
            );
            anyhow::ensure!(
                meets_reported_threshold(exact_metrics.recall_at_k[&10], 0.7315),
                "exact recall@10 {:.4} is below BM25 baseline 0.7315",
                exact_metrics.recall_at_k[&10]
            );
            anyhow::ensure!(
                meets_reported_threshold(exact_metrics.hit_at_k[&10], 0.8360),
                "exact hit@10 {:.4} is below BM25 baseline 0.8360",
                exact_metrics.hit_at_k[&10]
            );
            anyhow::ensure!(
                meets_reported_threshold(semantic_metrics.recall_at_k[&10], 0.7517),
                "semantic recall@10 {:.4} is below keyword-dominant baseline 0.7517",
                semantic_metrics.recall_at_k[&10]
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
