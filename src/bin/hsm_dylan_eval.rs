//! Offline paired retrieval evaluation. This is not a production DYLAN backend.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use hyper_stigmergy::company_os::company_memory_hybrid::{
    hybrid_search_memory_ids_with_options, HybridSearchOptions,
};
use hyper_stigmergy::company_os::memory_retrieval::RetrievalSurface;
use hyper_stigmergy::company_os::RetrievalIntent;
use hyper_stigmergy::eval::full_blend_bench::{ingest_dylan_fixture, score_rankings};
use hyper_stigmergy::eval::longmemeval_bench::load_pooled_corpus;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

#[derive(Deserialize)]
struct Embeddings {
    sessions: BTreeMap<String, Vec<f32>>,
    queries: BTreeMap<String, Vec<f32>>,
}

#[derive(Deserialize)]
struct Candidates {
    embeddings_sha256: String,
    dimensions: usize,
    k: usize,
    ef: usize,
    build_seconds: f64,
    batch_search_seconds: f64,
    candidates: BTreeMap<String, Vec<String>>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidate_path = std::env::var("HSM_DYLAN_EVAL_CANDIDATES")?;
    let output_path = std::env::var("HSM_DYLAN_EVAL_OUTPUT")?;
    let database_url = std::env::var("HSM_DYLAN_EVAL_DATABASE_URL")?;
    anyhow::ensure!(!Path::new(&output_path).exists(), "output already exists");
    let raw_embeddings = std::fs::read(root.join("runs/longmemeval_embeddings.json"))?;
    let embeddings: Embeddings = serde_json::from_slice(&raw_embeddings)?;
    let candidates: Candidates = serde_json::from_slice(&std::fs::read(candidate_path)?)?;
    anyhow::ensure!(
        format!("{:x}", Sha256::digest(&raw_embeddings)) == candidates.embeddings_sha256,
        "candidate and benchmark embeddings differ"
    );
    let corpus =
        load_pooled_corpus(&root.join("external/LongMemEval/data/longmemeval_oracle.json"))?;
    anyhow::ensure!(
        candidates.candidates.len() == corpus.queries.len(),
        "query count differs"
    );
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&database_url)
        .await?;
    let (database, data_dir): (String, String) =
        sqlx::query_as("SELECT current_database(), current_setting('data_directory')")
            .fetch_one(&pool)
            .await?;
    anyhow::ensure!(
        database == "dylan_eval" && data_dir.starts_with("/private/tmp/company-os-dylan-eval-"),
        "refusing to write outside a dedicated temporary evaluation database"
    );
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies (slug, display_name, hsmii_home, metadata) VALUES ($1, 'DYLAN evaluation', '/tmp/dylan-eval', '{}') RETURNING id",
    )
    .bind(format!("dylan-eval-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await?;

    let outcome = async {
        let started = Instant::now();
        let memory_to_session = ingest_dylan_fixture(&pool, company_id, &corpus, &embeddings.sessions).await?;
        let ingest_seconds = started.elapsed().as_secs_f64();
        let session_to_memory: BTreeMap<_, _> = memory_to_session
            .iter()
            .map(|(memory, session)| (session.as_str(), *memory))
            .collect();
        let mut arms = Vec::new();
        for (name, intent, replay) in [
            ("baseline_semantic", Some(RetrievalIntent::Semantic), false),
            ("dylan_semantic", Some(RetrievalIntent::Semantic), true),
            ("baseline_auto", None, false),
            ("dylan_auto", None, true),
        ] {
            let started = Instant::now();
            let mut rankings = BTreeMap::new();
            let mut replayed = 0;
            for query in &corpus.queries {
                let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
                options.limit = 20;
                options.intent_override = intent;
                options.surface = RetrievalSurface::Full;
                options.query_embedding = Some(embeddings.queries.get(&query.question_id)
                    .ok_or_else(|| anyhow::anyhow!("missing query embedding"))?.clone());
                let route = options.adaptive_plan(&query.question).primary_intent;
                if replay && route != RetrievalIntent::ExactFactual && route != RetrievalIntent::GlobalSynthesis {
                    let ids = candidates.candidates.get(&query.question_id)
                        .ok_or_else(|| anyhow::anyhow!("missing DYLAN query candidates"))?;
                    anyhow::ensure!(ids.len() == candidates.k, "candidate count differs");
                    options.dylan_candidates = Some(ids.iter().map(|id| {
                        session_to_memory.get(id.as_str()).copied().ok_or_else(|| anyhow::anyhow!("unknown candidate session"))
                    }).collect::<anyhow::Result<Vec<_>>>()?);
                }
                let (ids, meta) = hybrid_search_memory_ids_with_options(&pool, company_id, &query.question, &options).await?;
                if meta.dense_source == "dylan_eval_replay" { replayed += 1; }
                rankings.insert(query.question_id.clone(), ids.iter().filter_map(|id| memory_to_session.get(id).cloned()).collect());
            }
            let metrics = score_rankings(&corpus, name, &[1, 5, 10, 20], &rankings)?;
            arms.push(json!({"name": name, "metrics": metrics, "wall_seconds": started.elapsed().as_secs_f64(), "replayed_queries": replayed}));
        }
        let report = json!({
            "scope": "synthetic fixture seeded directly; experimental DYLAN candidate replay; full baseline scoring is retained for eligibility and exact rescoring; not a performance benchmark",
            "embeddings_sha256": candidates.embeddings_sha256,
            "dimensions": candidates.dimensions, "k": candidates.k, "ef": candidates.ef,
            "dylan_build_seconds": candidates.build_seconds, "dylan_batch_search_seconds": candidates.batch_search_seconds,
            "ingest_seconds": ingest_seconds, "arms": arms,
        });
        let mut file = OpenOptions::new().write(true).create_new(true).open(output_path)?;
        writeln!(file, "{}", serde_json::to_string_pretty(&report)?)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        anyhow::Ok(())
    }.await;
    let cleanup = sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await;
    pool.close().await;
    cleanup?;
    outcome
}
