//! Comparative evaluation harness for HSM-II vs baseline LLM.
//!
//! Runs 20 multi-session tasks through both a vanilla LLM (no memory) and
//! the full HSM-II pipeline (persistent memory + context ranking + reputation
//! routing), then produces a comparative report proving (or disproving)
//! the 30%+ improvement claim.
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────┐
//! │                   Eval Task Suite (19 tasks)            │
//! │   SE×5  ·  DS×5  ·  Biz×5  ·  Research×2  ·  Stress×2 │
//! └───────────────────┬─────────────────────────────────────┘
//!                     │
//!          ┌──────────┴──────────┐
//!          ▼                     ▼
//!   ┌─────────────┐      ┌─────────────┐
//!   │  Baseline    │      │  HSM-II     │
//!   │  Runner      │      │  Runner     │
//!   │              │      │             │
//!   │ • No memory  │      │ • Beliefs   │
//!   │ • No ranking │      │ • Ranking   │
//!   │ • No skills  │      │ • Skills    │
//!   │ • Session-   │      │ • Cross-    │
//!   │   scoped     │      │   session   │
//!   │   history    │      │   memory    │
//!   └──────┬───────┘      └──────┬──────┘
//!          │                     │
//!          ▼                     ▼
//!   ┌─────────────┐      ┌─────────────┐
//!   │  Turn        │      │  Turn       │
//!   │  Metrics     │      │  Metrics    │
//!   └──────┬───────┘      └──────┬──────┘
//!          │                     │
//!          └──────────┬──────────┘
//!                     ▼
//!          ┌─────────────────┐
//!          │  Comparison     │
//!          │  Report         │
//!          │                 │
//!          │ • Quality Δ     │
//!          │ • Recall Δ      │
//!          │ • Token Δ       │
//!          │ • Latency Δ     │
//!          │ • Domain split  │
//!          │ • Verdict       │
//!          └─────────────────┘
//! ```

/// Load `.env` from the repo root (or CWD) if present.
///
/// Call this as the first line of every eval `main()` so that `cargo run`
/// picks up API keys without requiring the caller to `source .env` first.
/// Already-set env vars are never overwritten (dotenvy semantics).
pub fn init_eval_env() {
    let _ = dotenvy::dotenv();
}

/// Model id for eval binaries when no env is set.
///
/// Resolution order: **`DEFAULT_LLM_MODEL`** (e.g. `openrouter/...` / `openai/...`) → **`OLLAMA_MODEL`**
/// → fallback [`crate::model_config::defaults::LOCAL_CHAT`] (pull it with `ollama pull` if you only use local Ollama).
pub fn eval_llm_model_from_env() -> String {
    let raw = std::env::var("DEFAULT_LLM_MODEL")
        .or_else(|_| std::env::var("OLLAMA_MODEL"))
        .unwrap_or_else(|_| crate::model_config::defaults::LOCAL_CHAT.to_string());
    // OpenRouter (and OpenAI-compatible) expect `openai/gpt-5.4`, not `openrouter/openai/gpt-5.4`.
    raw.strip_prefix("openrouter/")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or(raw)
}

pub mod artifacts;
pub mod autoreason;
pub mod calibration;
pub mod compounding;
pub mod external;
pub mod full_blend_bench;
pub mod hsm_native_metrics;
pub mod hsm_native_tasks;
pub mod hybrid_retrieval;
pub mod judges;
pub mod longmemeval_bench;
pub mod longmemeval_quick_match;
pub mod memory_graph;
pub mod memory_graph_sqlite;
pub mod metrics;
pub mod proposer;
pub mod run_store;
pub mod runner;
mod runtime_adapter;
pub mod suites;
pub mod tasks;
pub mod trace;

pub use artifacts::{
    append_runs_index, default_runs_index, try_git_head, write_jsonl, write_manifest,
    write_turn_metrics_jsonl, ArtifactPaths, RunManifest, RunManifestParams,
};
pub use autoreason::{
    borda_points_from_slot_order, parse_judge_ranking_1based, run_autoreason, AutoreasonConfig,
    AutoreasonOutput, AutoreasonRoundRecord,
};
pub use calibration::{
    calibration_report, load_gold_labels, CalibrationReport, GoldFile, GoldTurnLabel,
};
pub use compounding::{
    run_compounding, run_compounding_agent, CompoundingEpoch, CompoundingReport, CompoundingTrend,
    MetricTrend,
};
pub use external::{
    run_external_batch_sync, run_external_sync, ExternalBenchmarkBatch,
    ExternalBenchmarkBatchResult, ExternalBenchmarkResult, ExternalBenchmarkSpec,
};
pub use hsm_native_metrics::{
    score_task, summarize_results, HsmNativeReport, HsmNativeSuiteSummary, HsmNativeTaskResult,
};
pub use hsm_native_tasks::{
    built_in_hsm_native_tasks, HsmNativeGold, HsmNativeSession, HsmNativeTask, HsmNativeTurn,
};
pub use judges::{
    evaluate_turn_rubric, grounding_metrics, injected_text_for_grounding_overlap,
    llm_judge_enabled, llm_judge_turn, parse_tool_json, tool_metrics, RubricExtras,
};
pub use memory_graph::{
    BeliefSnapshot, BipartiteMemoryGraph, HsmMemorySnapshot, Incidence, MemoryEntity, MemoryLayer,
    ReifiedFact, SessionSummarySnapshot, SkillSnapshot, TypedClaimSnapshot,
};
pub use memory_graph_sqlite::{
    delete_all_graph_rows, ingest_json_file, init_schema as init_memory_graph_sqlite_schema,
    upsert_bipartite_graph as upsert_memory_graph_sqlite, MEMORY_GRAPH_DDL,
};
pub use metrics::{
    compare, print_report, turn_rubric_composite, ComparisonReport, ImprovementMetrics,
    RunnerMetrics, RunnerSummary, TurnMetrics,
};
pub use proposer::{
    build_proposer_context, discover_harness_rust_sources, ProposerContext, ProposerOptions,
};
pub use run_store::{
    clear_runs, hash_index_line, ingest_jsonl, insert_index_jsonl_line, open_run_store,
    query_best_objective, query_by_harness, query_by_run_dir_contains, query_recent, rebuild_fts,
    row_count, search_fts, sync_index_line_to_sqlite, RunRow,
};
pub use runner::{
    compaction_failure_pairs_from, write_compaction_failure_pairs, BaselineRunner,
    CompactionFailurePair, DomainMemoryProfile, HarnessPolicy, HsmRunner, HsmRunnerConfig,
    ResolvedMemoryInjection,
};
pub use suites::{eval_tasks_for_suite, filter_tasks, parse_weighted_suites, WeightedEvalSuite};
pub use tasks::{
    load_eval_suite, suite_council_vs_single, suite_memory_retrieval, suite_tool_routing, EvalTask,
};
pub use trace::{BeliefRankEntry, HsmTurnTrace, RankedContextResult};

#[cfg(test)]
mod company_os_retrieval_acceptance;
