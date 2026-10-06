//! Production Postgres retrieval gate over the pooled LongMemEval corpus.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::time::Instant;

use futures::FutureExt;
use hyper_stigmergy::company_os::RetrievalIntent;
use hyper_stigmergy::eval::full_blend_bench::{
    auto_route_traces, dense_route_diagnostics, ingest_pooled_corpus, ingested_corpus_text_variant,
    meets_reported_threshold, rank_all_queries_for_route, route_distribution, score_rankings,
    score_rankings_by_route, AUTO_HIT_AT_10_FLOOR, AUTO_RECALL_AT_10_FLOOR,
};
use hyper_stigmergy::eval::hybrid_retrieval::HybridWeights;
use hyper_stigmergy::eval::longmemeval_bench::{load_pooled_corpus, run_embedded_arm};
use serde::Deserialize;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

/// BM25 baseline recall@10 for the exact-lexical route, and its paired
/// hit@10 — the two figures `full_blend_bench`'s own test compares against.
/// Named so the three repeated literals below can't drift from each other by
/// a typo; the value itself is a recorded historical baseline, not derived.
const EXACT_RECALL_AT_10_BASELINE: f64 = 0.7315;
const EXACT_HIT_AT_10_BASELINE: f64 = 0.8360;
/// Keyword-dominant baseline recall@10 for the semantic route.
const SEMANTIC_RECALL_AT_10_BASELINE: f64 = 0.7517;

#[derive(Deserialize)]
struct EmbeddingsFile {
    model: String,
    dimensions: usize,
    sessions: BTreeMap<String, Vec<f32>>,
    queries: BTreeMap<String, Vec<f32>>,
}

fn truthy_env(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let corpus =
        load_pooled_corpus(&root.join("external/LongMemEval/data/longmemeval_oracle.json"))?;
    if truthy_env("HSM_FULL_BLEND_ROUTES_ONLY") {
        // Offline diagnostic: which rule routes each question, with no
        // database, embeddings, or retrieval involved.
        let traces = auto_route_traces(&corpus);
        let distribution = route_distribution(&traces);
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "diagnostic_mode": "routes_only",
                "queries": traces.len(),
                "auto_route_distribution": distribution,
                "auto_route_traces": traces,
            }))?
        );
        return Ok(());
    }
    let embeddings: EmbeddingsFile = serde_json::from_str(&std::fs::read_to_string(
        root.join("runs/longmemeval_embeddings.json"),
    )?)?;
    let database_url =
        std::env::var("HSM_COMPANY_OS_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))?;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await?;
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
           VALUES ($1, 'LongMemEval full-blend eval', '/tmp/longmemeval-eval', '{}')
           RETURNING id"#,
    )
    .bind(format!("longmemeval-eval-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await?;

    let result = AssertUnwindSafe(async {
        let ingest_started = Instant::now();
        let memory_to_session =
            ingest_pooled_corpus(&pool, company_id, &corpus, &embeddings.sessions).await?;
        let ingest_wall = ingest_started.elapsed().as_secs_f64();
        let cutoffs = [1usize, 5, 10, 20];

        let exact_started = Instant::now();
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
                "diagnostic_mode": "exact_only",
                "exact_metrics": exact_metrics,
                "ingest_wall_seconds": ingest_wall,
                "exact_retrieval_wall_seconds": exact_wall,
            });
            std::fs::write(
                root.join("runs/retrieval_bench_full_blend.json"),
                serde_json::to_string_pretty(&artifact)?,
            )?;
            println!(
                "exact recall@10={:.4} hit@10={:.4} wall={:.1}s",
                exact_metrics.recall_at_k[&10], exact_metrics.hit_at_k[&10], exact_wall
            );
            anyhow::ensure!(
                meets_reported_threshold(exact_metrics.recall_at_k[&10], EXACT_RECALL_AT_10_BASELINE),
                "exact recall@10 {:.4} is below BM25 baseline {:.4}",
                exact_metrics.recall_at_k[&10],
                EXACT_RECALL_AT_10_BASELINE
            );
            anyhow::ensure!(
                meets_reported_threshold(exact_metrics.hit_at_k[&10], EXACT_HIT_AT_10_BASELINE),
                "exact hit@10 {:.4} is below BM25 baseline {:.4}",
                exact_metrics.hit_at_k[&10],
                EXACT_HIT_AT_10_BASELINE
            );
            return anyhow::Ok(());
        }

        let dense_diagnostics =
            dense_route_diagnostics(&pool, company_id, &corpus, &embeddings.queries).await?;
        let stored_body_corpus = ingested_corpus_text_variant(
            &pool,
            company_id,
            &corpus,
            &memory_to_session,
            false,
            false,
        )
        .await?;
        let stored_all_fields_corpus = ingested_corpus_text_variant(
            &pool,
            company_id,
            &corpus,
            &memory_to_session,
            true,
            true,
        )
        .await?;
        let stored_body_reference_metrics = run_embedded_arm(
            &stored_body_corpus,
            &cutoffs,
            HybridWeights::default(),
            "stored_body_reference_30_70",
            &embeddings.sessions,
            &embeddings.queries,
        )?;
        let stored_all_fields_reference_metrics = run_embedded_arm(
            &stored_all_fields_corpus,
            &cutoffs,
            HybridWeights::default(),
            "stored_all_fields_reference_30_70",
            &embeddings.sessions,
            &embeddings.queries,
        )?;

        let semantic_started = Instant::now();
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

        let auto_started = Instant::now();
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
        let auto_traces = auto_route_traces(&corpus);
        let auto_route_distribution = route_distribution(&auto_traces);
        let auto_metrics_by_route = score_rankings_by_route(
            &corpus,
            "postgres_adaptive_auto",
            &cutoffs,
            &auto_rankings,
            &auto_traces,
        )?;
        std::fs::write(
            root.join("runs/retrieval_bench_auto_routes.json"),
            serde_json::to_string_pretty(&json!({
                "auto_route_distribution": auto_route_distribution,
                "auto_route_traces": auto_traces,
            }))?,
        )?;

        let artifact = json!({
            "exact_metrics": exact_metrics,
            "semantic_metrics": semantic_metrics,
            "auto_metrics": auto_metrics,
            "auto_route_distribution": auto_route_distribution,
            "auto_metrics_by_route": auto_metrics_by_route,
            "embedder": {
                "model": embeddings.model,
                "source_dimensions": embeddings.dimensions,
                "stored_vector_dimensions": 768,
                "note": "full embeddings retained for bounded exact fusion; 768-d MRL vectors retained for pgvector ANN",
            },
            "dense_route_diagnostics": dense_diagnostics,
            "stored_text_reference_metrics": {
                "body_only": stored_body_reference_metrics,
                "all_indexed_fields": stored_all_fields_reference_metrics,
            },
            "ingest_wall_seconds": ingest_wall,
            "exact_retrieval_wall_seconds": exact_wall,
            "semantic_retrieval_wall_seconds": semantic_wall,
            "auto_retrieval_wall_seconds": auto_wall,
            "blend": "company_memory_hybrid adaptive exact, semantic, and auto routes",
        });
        std::fs::write(
            root.join("runs/retrieval_bench_full_blend.json"),
            serde_json::to_string_pretty(&artifact)?,
        )?;
        println!(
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
        for (intent, metrics) in &auto_metrics_by_route {
            println!(
                "auto route {intent}: queries={} recall@10={:.4} hit@10={:.4}",
                metrics.queries, metrics.recall_at_k[&10], metrics.hit_at_k[&10],
            );
        }
        anyhow::ensure!(
            meets_reported_threshold(exact_metrics.recall_at_k[&10], EXACT_RECALL_AT_10_BASELINE),
            "exact recall@10 {:.4} is below BM25 baseline {:.4}",
            exact_metrics.recall_at_k[&10],
            EXACT_RECALL_AT_10_BASELINE
        );
        anyhow::ensure!(
            meets_reported_threshold(exact_metrics.hit_at_k[&10], EXACT_HIT_AT_10_BASELINE),
            "exact hit@10 {:.4} is below BM25 baseline {:.4}",
            exact_metrics.hit_at_k[&10],
            EXACT_HIT_AT_10_BASELINE
        );
        anyhow::ensure!(
            meets_reported_threshold(semantic_metrics.recall_at_k[&10], SEMANTIC_RECALL_AT_10_BASELINE),
            "semantic recall@10 {:.4} is below keyword-dominant baseline {:.4}",
            semantic_metrics.recall_at_k[&10],
            SEMANTIC_RECALL_AT_10_BASELINE
        );
        anyhow::ensure!(
            meets_reported_threshold(auto_metrics.recall_at_k[&10], AUTO_RECALL_AT_10_FLOOR),
            "auto recall@10 {:.4} is below the recorded auto-route floor {:.4}",
            auto_metrics.recall_at_k[&10],
            AUTO_RECALL_AT_10_FLOOR
        );
        anyhow::ensure!(
            meets_reported_threshold(auto_metrics.hit_at_k[&10], AUTO_HIT_AT_10_FLOOR),
            "auto hit@10 {:.4} is below the recorded auto-route floor {:.4}",
            auto_metrics.hit_at_k[&10],
            AUTO_HIT_AT_10_FLOOR
        );
        anyhow::Ok(())
    })
    .catch_unwind()
    .await;
    // Flatten the panic-catch layer: a panicking gate becomes an ordinary
    // error result instead of unwinding straight through `main` and skipping
    // the tenant cleanup below, which previously stranded the throwaway
    // company row (and its ingested memories) in the real Company OS DB.
    let result: anyhow::Result<()> = match result {
        Ok(inner) => inner,
        Err(_) => Err(anyhow::anyhow!("full-blend gate task panicked")),
    };

    // Best-effort cleanup of the throwaway eval tenant. A failed DELETE here
    // must not replace the actual gate verdict (`result`, which CI keys on)
    // with a cleanup error — log it instead. A stranded eval company row is
    // an operational cost of this direct-DB tool, not the gate's outcome.
    if let Err(cleanup_err) = sqlx::query("DELETE FROM companies WHERE id = $1")
        .bind(company_id)
        .execute(&pool)
        .await
    {
        eprintln!("warning: failed to delete throwaway eval company {company_id}: {cleanup_err}");
    }
    result
}
