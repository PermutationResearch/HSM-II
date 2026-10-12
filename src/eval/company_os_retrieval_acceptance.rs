//! Opt-in synthetic acceptance runner over real Company OS PostgreSQL seams.
//! Missing embedding/rerank services produce BLOCKED arms, never fabricated vectors.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::adaptive_retrieval::RetrievalIntent;
use crate::company_os::company_memory_hybrid as retrieval;
use crate::company_os::memory_engine::build_memory_context_addon;
use crate::company_os::memory_retrieval::{RetrievalPath, RetrievalSurface};
use crate::eval::full_blend_bench::score_rankings;
use crate::eval::longmemeval_bench::{BenchCorpus, BenchQuery, BenchSession};

#[derive(Deserialize)]
struct Fixture {
    schema: String,
    evidence_class: String,
    sessions: Vec<Session>,
    queries: Vec<Query>,
}
#[derive(Deserialize)]
struct Session {
    id: String,
    text: String,
    state: String,
}
#[derive(Deserialize)]
struct Query {
    id: String,
    text: String,
    answers: Vec<String>,
}
struct Environment(Vec<(String, Option<OsString>)>);
impl Environment {
    fn set(&mut self, key: &str, value: &str) {
        if !self.0.iter().any(|(name, _)| name == key) {
            self.0.push((key.into(), std::env::var_os(key)));
        }
        std::env::set_var(key, value);
    }
}
impl Drop for Environment {
    fn drop(&mut self) {
        for (name, previous) in self.0.drain(..).rev() {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Use the repo wrapper with the exact ignored-test name; SQLx owns the disposable
/// database. The report path is mandatory and must not already exist.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
#[ignore = "opt-in synthetic acceptance benchmark; requires output path and optional real providers"]
async fn run_synthetic_company_os_retrieval_acceptance(pool: PgPool) {
    let result = run(&pool).await;
    assert!(result.is_ok(), "synthetic acceptance runner: {result:?}");
}

async fn run(pool: &PgPool) -> anyhow::Result<()> {
    let _lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let output = std::env::var("HSM_RETRIEVAL_ACCEPTANCE_OUTPUT")?;
    anyhow::ensure!(
        !std::path::Path::new(&output).exists(),
        "refusing report replacement"
    );
    let bytes = include_bytes!("../../tests/fixtures/company-os-retrieval-synthetic-v1.json");
    let fixture: Fixture = serde_json::from_slice(bytes)?;
    anyhow::ensure!(
        fixture.schema == "hsm.company_os.synthetic_retrieval_corpus.v1",
        "corpus schema"
    );
    let corpus = BenchCorpus {
        sessions: fixture
            .sessions
            .iter()
            .map(|s| BenchSession {
                session_id: s.id.clone(),
                text: s.text.clone(),
            })
            .collect(),
        queries: fixture
            .queries
            .iter()
            .map(|q| BenchQuery {
                question_id: q.id.clone(),
                question: q.text.clone(),
                answer_session_ids: q.answers.iter().cloned().collect(),
            })
            .collect(),
    };
    let company: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'SYNTHETIC retrieval acceptance') RETURNING id")
        .bind(format!("synthetic-retrieval-{}", Uuid::new_v4())).fetch_one(pool).await?;
    let foreign: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'SYNTHETIC foreign retrieval tenant') RETURNING id")
        .bind(format!("synthetic-foreign-{}", Uuid::new_v4())).fetch_one(pool).await?;
    let mut source_rows = BTreeMap::new();
    let mut id_to_session = BTreeMap::new();
    // Fixture setup is direct disposable-DB seeding, not an ingest/admission proof.
    for session in &fixture.sessions {
        let tenant = if session.state == "foreign" {
            foreign
        } else {
            company
        };
        let memory: Uuid = sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,summary_l1,source,is_latest,valid_from,valid_to) VALUES($1,'shared',$2,$3,$3,$3,'synthetic_acceptance_fixture',$4,CASE WHEN $5='future' THEN now()+interval '1 day' ELSE NULL END,CASE WHEN $5='expired' THEN now()-interval '1 day' ELSE NULL END) RETURNING id",
        ).bind(tenant).bind(&session.id).bind(&session.text).bind(session.state != "superseded").bind(&session.state).fetch_one(pool).await?;
        let artifact: Uuid = sqlx::query_scalar("INSERT INTO memory_artifacts(company_id,memory_id,media_type,source_type,source_uri,extracted_text,extraction_status) VALUES($1,$2,'text/plain','synthetic_acceptance_fixture',$3,$4,'indexed') RETURNING id")
            .bind(tenant).bind(memory).bind(format!("synthetic-retrieval-v1://{}",session.id)).bind(&session.text).fetch_one(pool).await?;
        let chunk: Uuid = sqlx::query_scalar("INSERT INTO memory_chunks(company_id,artifact_id,memory_id,chunk_index,text,summary_l0,summary_l1) VALUES($1,$2,$3,0,$4,$4,$4) RETURNING id")
            .bind(tenant).bind(artifact).bind(memory).bind(&session.text).fetch_one(pool).await?;
        id_to_session.insert(memory, session.id.clone());
        source_rows.insert(session.id.clone(), (memory, chunk));
    }
    let mut env = Environment(Vec::new());
    env.set("HSM_MEMORY_RRF_WEIGHT_RECENCY", "0");
    env.set("HSM_MEMORY_RRF_WEIGHT_TEMPORAL", "0");
    env.set("HSM_MEMORY_RRF_WEIGHT_GRAPH", "0");
    env.set("HSM_MEMORY_RERANK_BUILTIN", "false");
    let client = reqwest::Client::new();
    let embedding_enabled =
        std::env::var("HSM_RETRIEVAL_ACCEPTANCE_REAL_EMBEDDINGS").as_deref() == Ok("1");
    let mut query_vectors = BTreeMap::new();
    let mut embedding_failure = None;
    let embedding_started = Instant::now();
    if embedding_enabled {
        // Call the SAME configured embedder and revision-fenced vector writer used
        // by production. No constant, hashed-token or hand-authored vectors.
        let embeddings = async {
            for session in &corpus.sessions {
                let vector = retrieval::ollama_embed_text(&client, &session.text).await?;
                anyhow::ensure!(
                    !vector.is_empty() && vector.iter().all(|n| n.is_finite()),
                    "invalid embedding"
                );
                let (memory, chunk) = source_rows[&session.session_id];
                let source = retrieval::load_entry_embedding_source(pool, memory)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("missing fixture memory"))?;
                anyhow::ensure!(
                    retrieval::store_entry_embedding_if_current(
                        pool,
                        memory,
                        &source,
                        RetrievalSurface::Full,
                        &vector
                    )
                    .await?,
                    "embedding revision fence"
                );
                let source = retrieval::load_chunk_embedding_source(pool, chunk)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("missing fixture chunk"))?;
                anyhow::ensure!(
                    retrieval::store_chunk_embedding_if_current(pool, chunk, &source, &vector)
                        .await?,
                    "chunk embedding revision fence"
                );
            }
            for query in &corpus.queries {
                query_vectors.insert(
                    query.question_id.clone(),
                    retrieval::ollama_embed_text(&client, &query.question).await?,
                );
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if embeddings.is_err() {
            // Do not serialize provider error bodies, credentials or private URLs.
            embedding_failure =
                Some("configured embedding service failed; see operator diagnostics");
            query_vectors.clear();
        }
    }
    let embedding_latency_ms =
        embedding_enabled.then(|| embedding_started.elapsed().as_secs_f64() * 1000.0);
    let rerank_url = std::env::var("HSM_MEMORY_RERANK_URL").unwrap_or_default();
    env.set("HSM_MEMORY_RERANK_URL", "");
    let mut arms = Vec::new();
    for arm in ["lexical", "vector", "hybrid", "reranked", "context"] {
        let needs_vector = matches!(arm, "vector" | "hybrid" | "reranked");
        if needs_vector && query_vectors.len() != corpus.queries.len() {
            arms.push(json!({"arm":arm,"status":"blocked","reason":embedding_failure.unwrap_or("real embeddings were not explicitly enabled")}));
            continue;
        }
        if arm == "reranked" && rerank_url.trim().is_empty() {
            arms.push(json!({"arm":arm,"status":"blocked","reason":"genuine HTTP reranker is not configured"}));
            continue;
        }
        let lexical_weight = if arm == "vector" { "0" } else { "0.70" };
        let dense_weight = if arm == "vector" { "1" } else { "0.30" };
        env.set("HSM_MEMORY_FUSION_WEIGHT_LEXICAL", lexical_weight);
        env.set("HSM_MEMORY_FUSION_WEIGHT_DENSE", dense_weight);
        env.set(
            "HSM_MEMORY_EMBED_ENABLED",
            if needs_vector { "true" } else { "false" },
        );
        env.set(
            "HSM_MEMORY_RERANK_URL",
            if arm == "reranked" { &rerank_url } else { "" },
        );
        let config = json!({"arm":arm,"limit":3,"latest_only":true,"valid_at":"request_time","surface":"full","lexical_weight":lexical_weight,"dense_weight":dense_weight,"embedding_space":retrieval::current_embedding_space(),"reranker_endpoint_sha256":hash(rerank_url.as_bytes()),"recency_weight":0,"temporal_weight":0,"graph_weight":0});
        let mut cases = Vec::new();
        let mut rankings = BTreeMap::new();
        let mut reranked_any = false;
        let mut failed = false;
        for query in &corpus.queries {
            let mut options = retrieval::HybridSearchOptions::for_scope("shared", Uuid::nil());
            options.surface = RetrievalSurface::Full;
            options.limit = 3;
            options.intent_override = Some(if needs_vector {
                RetrievalIntent::Semantic
            } else {
                RetrievalIntent::ExactFactual
            });
            options.path = if needs_vector {
                RetrievalPath::Deep
            } else {
                RetrievalPath::Fast
            };
            options.query_embedding = query_vectors.get(&query.question_id).cloned();
            let start = Instant::now();
            let (matches, reranked, context) = if arm == "context" {
                let addon = build_memory_context_addon(
                    pool,
                    company,
                    &query.question,
                    &options,
                    "SYNTHETIC acceptance context",
                )
                .await?;
                (addon.matches, false, Some(addon.markdown))
            } else {
                let (matches, meta) =
                    retrieval::hybrid_search_memory_debug(pool, company, &query.question, &options)
                        .await?;
                (matches, meta.reranked, None)
            };
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            reranked_any |= reranked;
            let ranked: Vec<String> = matches
                .iter()
                .filter_map(|m| id_to_session.get(&m.id).cloned())
                .collect();
            let current_source_only = matches.iter().all(|m| {
                fixture
                    .sessions
                    .iter()
                    .any(|s| id_to_session.get(&m.id) == Some(&s.id) && s.state == "current")
            });
            let citations_valid = matches.iter().all(|m| {
                !m.supporting_chunks.is_empty()
                    && context
                        .as_ref()
                        .is_none_or(|text| text.contains(&m.id.to_string()))
            });
            let found = query
                .answer_session_ids
                .iter()
                .filter(|id| ranked.iter().any(|r| r == *id))
                .count();
            let abstained = ranked.is_empty();
            let case_pass = current_source_only
                && citations_valid
                && if query.answer_session_ids.is_empty() {
                    abstained
                } else {
                    found == query.answer_session_ids.len()
                };
            failed |= !case_pass;
            cases.push(json!({"case":query.question_id,"ranked":ranked,"latency_ms":elapsed_ms,"recall_at_3":if query.answer_session_ids.is_empty(){Value::Null}else{json!(found as f64/query.answer_session_ids.len() as f64)},"precision_at_3":found as f64/matches.len().max(1) as f64,"expected_abstention":query.answer_session_ids.is_empty(),"abstained":abstained,"current_source_only":current_source_only,"citations_valid":citations_valid,"citations":matches.iter().map(|m|json!({"memory_id":m.id,"token":format!("[memory:{}]",m.id),"chunks":m.supporting_chunks})).collect::<Vec<_>>(),"passed":case_pass,"reranked":reranked}));
            rankings.insert(query.question_id.clone(), ranked);
        }
        let metrics = score_rankings(&corpus, arm, &[1, 3], &rankings)?;
        let status = if arm == "reranked" && !reranked_any {
            "blocked"
        } else if failed {
            "measured_fail"
        } else {
            "measured_pass"
        };
        arms.push(json!({"arm":arm,"status":status,"config_sha256":hash(&serde_json::to_vec(&config)?),"configuration":config,"metrics":metrics,"cases":cases}));
    }
    let complete = arms.iter().all(|arm| arm["status"] == "measured_pass");
    let report = json!({"schema":"hsm.company_os.synthetic_retrieval_acceptance.v1","evidence_class":fixture.evidence_class,"representative_customer_quality":false,"corpus_sha256":hash(bytes),"fixture_seeding":"disposable PostgreSQL rows; not ingest admission evidence","source_commit":crate::eval::artifacts::try_git_head(),"embedding_latency_ms":embedding_latency_ms,"provider_cost":null,"provider_cost_status":"unmeasured; no zero-cost claim","arms":arms,"all_five_arms_passed":complete});
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec_pretty(&report)?)?;
    anyhow::ensure!(
        complete,
        "acceptance incomplete: inspect written measured/blocked arm results"
    );
    Ok(())
}
