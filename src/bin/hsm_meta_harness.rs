use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use clap::{Parser, Subcommand};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;

use hsm_agent_runtime::RuntimeSurface;
use hyper_stigmergy::eval::{
    append_runs_index, compare, default_runs_index, eval_tasks_for_suite, filter_tasks,
    init_eval_env, parse_weighted_suites, sync_index_line_to_sqlite, write_jsonl, write_manifest,
    write_turn_metrics_jsonl, ArtifactPaths, BaselineRunner, HsmRunner, HsmRunnerConfig,
    RunManifest, RunManifestParams, RunnerMetrics, WeightedEvalSuite,
};
use hyper_stigmergy::llm::client::LlmClient;

const DEFAULT_PROMOTE_TO: &str = "config/hsm_harness.default.json";
const MAX_CANDIDATE_CONFIG_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Parser)]
#[command(name = "hsm_meta_harness")]
#[command(about = "Phase-1 Meta-Harness search over HSM eval harness knobs")]
struct TopCli {
    #[command(subcommand)]
    command: Option<Commands>,

    #[command(flatten)]
    search: SearchArgs,
}

#[derive(Subcommand)]
enum Commands {
    /// Copy a winning `best_config.json` (or any harness JSON) to the default path for reuse
    Promote {
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        to: Option<PathBuf>,
    },
}

#[derive(Parser)]
struct SearchArgs {
    #[arg(long, default_value_t = 12)]
    candidates: usize,
    #[arg(long)]
    limit: Option<usize>,
    #[arg(long, default_value_t = 42)]
    seed: u64,
    /// Output root directory (default: `runs/run_<unix_ts>/`).
    #[arg(long)]
    out_dir: Option<PathBuf>,
    #[arg(long)]
    suite: Option<String>,
    /// Multi-suite transfer objective: `memory:1,tool:0.5,council:1` (weights optional, default 1). Overrides `--suite` when set.
    #[arg(long)]
    suites: Option<String>,
    #[arg(long)]
    tasks: Option<String>,
    /// Record HSM retrieval/skill traces per suite under each candidate directory.
    #[arg(long, default_value_t = false)]
    trace: bool,
    /// Skip appending to `runs/runs_index.jsonl` (on by default). A plain bool
    /// field with `default_value_t = true` cannot be disabled via clap's
    /// `ArgAction::SetTrue`, so this is a negated opt-out flag instead.
    #[arg(long, default_value_t = false)]
    no_write_runs_index: bool,
    /// JSON file: array of [`HsmRunnerConfig`] or `{\"candidates\":[...]}`. Also `HSM_META_HARNESS_CONFIG`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Skip seeding the search with the baked-in default config as a
    /// candidate (included by default). A plain bool field with
    /// `default_value_t = true` cannot be disabled via clap's
    /// `ArgAction::SetTrue`, so this is a negated opt-out flag instead.
    #[arg(long, default_value_t = false)]
    no_include_default: bool,
    #[arg(long, default_value_t = 0.35)]
    objective_keyword_weight: f64,
    /// Prioritize rubric composite over recall in the meta objective (defaults tuned for quality-first search).
    #[arg(long, default_value_t = 0.3)]
    objective_recall_weight: f64,
    #[arg(long, default_value_t = 0.25)]
    objective_latency_penalty: f64,
    #[arg(long, default_value_t = 1.0)]
    objective_rubric_weight: f64,
    /// Re-run each candidate's identical config this many times to estimate
    /// stddev/CI95 from LLM sampling noise. This does not vary the seed or
    /// any other field per repetition, so it is not a bootstrap over inputs.
    #[arg(long, default_value_t = 3)]
    bootstrap_runs: usize,
    /// Minimum total tasks required unless `--allow-small-sample` is set.
    #[arg(long, default_value_t = 6)]
    min_total_tasks: usize,
    /// Allow tiny sample sizes (e.g., smoke runs) without hard failure.
    #[arg(long, default_value_t = false)]
    allow_small_sample: bool,
    /// Skip requiring the CI lower bound to be > 0 before promoting a winner
    /// (required by default). A plain bool field with `default_value_t = true`
    /// cannot be disabled via clap's `ArgAction::SetTrue`, so this is a
    /// negated opt-out flag instead.
    #[arg(long, default_value_t = false)]
    no_require_positive_ci: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PerSuiteEvalSummary {
    suite_name: String,
    weight: f64,
    task_count: usize,
    hsm_avg_keyword_score: f64,
    hsm_avg_recall_score: f64,
    hsm_avg_rubric_composite: f64,
    hsm_rubric_pass_rate: f64,
    hsm_avg_latency_ms: f64,
    keyword_delta_vs_baseline: f64,
    recall_delta_vs_baseline: f64,
    rubric_composite_delta: f64,
    rubric_pass_rate_delta: f64,
    latency_ratio_vs_baseline: f64,
    objective_score: f64,
    verdict: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CandidateResult {
    candidate_id: String,
    config: HsmRunnerConfig,
    avg_keyword_score: f64,
    avg_recall_score: f64,
    avg_rubric_composite: f64,
    rubric_pass_rate: f64,
    avg_latency_ms: f64,
    keyword_delta_vs_baseline: f64,
    recall_delta_vs_baseline: f64,
    rubric_composite_delta: f64,
    rubric_pass_rate_delta: f64,
    latency_ratio_vs_baseline: f64,
    objective_score: f64,
    objective_stddev: f64,
    objective_ci95_lower: f64,
    bootstrap_runs: usize,
    winner_eligible: bool,
    verdict: String,
    #[serde(default)]
    per_suite: Vec<PerSuiteEvalSummary>,
}

struct ObjectiveScoreParams {
    keyword_delta: f64,
    recall_delta: f64,
    rubric_delta: f64,
    latency_ratio_vs_baseline: f64,
    kw_w: f64,
    recall_w: f64,
    rubric_w: f64,
    latency_penalty_w: f64,
}

fn objective_score(p: ObjectiveScoreParams) -> f64 {
    let ObjectiveScoreParams {
        keyword_delta,
        recall_delta,
        rubric_delta,
        latency_ratio_vs_baseline,
        kw_w,
        recall_w,
        rubric_w,
        latency_penalty_w,
    } = p;
    let latency_penalty = (latency_ratio_vs_baseline - 1.0).max(0.0);
    (kw_w * keyword_delta) + (recall_w * recall_delta) + (rubric_w * rubric_delta)
        - (latency_penalty_w * latency_penalty)
}

fn pareto_dominates(a: &CandidateResult, b: &CandidateResult) -> bool {
    let kw_ge = a.keyword_delta_vs_baseline >= b.keyword_delta_vs_baseline;
    let rec_ge = a.recall_delta_vs_baseline >= b.recall_delta_vs_baseline;
    let rub_ge = a.rubric_composite_delta >= b.rubric_composite_delta;
    let lat_le = a.latency_ratio_vs_baseline <= b.latency_ratio_vs_baseline;
    let strict_better = a.keyword_delta_vs_baseline > b.keyword_delta_vs_baseline
        || a.recall_delta_vs_baseline > b.recall_delta_vs_baseline
        || a.rubric_composite_delta > b.rubric_composite_delta
        || a.latency_ratio_vs_baseline < b.latency_ratio_vs_baseline;
    kw_ge && rec_ge && rub_ge && lat_le && strict_better
}

fn pareto_frontier(results: &[CandidateResult]) -> Vec<CandidateResult> {
    results
        .iter()
        .filter(|c| {
            !results
                .iter()
                .any(|o| o.candidate_id != c.candidate_id && pareto_dominates(o, c))
        })
        .cloned()
        .collect()
}

#[derive(Serialize)]
struct ParetoFrontierExport {
    maximize: [&'static str; 3],
    minimize: [&'static str; 1],
    count: usize,
    points: Vec<ParetoPoint>,
}

#[derive(Serialize)]
struct ParetoPoint {
    candidate_id: String,
    keyword_delta_vs_baseline: f64,
    recall_delta_vs_baseline: f64,
    rubric_composite_delta: f64,
    latency_ratio_vs_baseline: f64,
    avg_latency_ms: f64,
    objective_score: f64,
}

fn sample_config(rng: &mut StdRng) -> HsmRunnerConfig {
    HsmRunnerConfig {
        context_top_k: rng.gen_range(2..=8),
        context_score_threshold: rng.gen_range(0.05..=0.35),
        summary_score_threshold: rng.gen_range(0.04..=0.22),
        skill_success_threshold: rng.gen_range(0.45..=0.75),
        skill_reputation_alpha: rng.gen_range(0.1..=0.6),
        store_belief_min_score: rng.gen_range(0.2..=0.6),
        context_char_budget: rng.gen_range(800..=6000),
        include_session_summaries: rng.gen_bool(0.8),
        inject_memory_context: rng.gen_bool(0.85),
        domain_memory_profiles: HashMap::new(),
        max_belief_snippet_chars: rng.gen_range(180..=450),
        max_summary_snippet_chars: rng.gen_range(220..=500),
        max_session_summaries: rng.gen_range(1..=4),
        max_beliefs_per_session: if rng.gen_bool(0.15) {
            None
        } else {
            Some(rng.gen_range(1..=6))
        },
        query_overlap_weight: rng.gen_range(0.05..=0.3),
        domain_match_bonus: rng.gen_range(0.1..=0.7),
        same_task_bonus: rng.gen_range(0.1..=0.9),
        belief_keyword_overlap_weight: rng.gen_range(0.05..=0.4),
        llm_temperature: rng.gen_range(0.1..=0.6),
        llm_max_tokens: rng.gen_range(700..=2000),
        memory_entrypoint_max_lines: rng.gen_range(50..=300),
        memory_entrypoint_max_bytes: rng.gen_range(5_000..=40_000),
        session_compaction_enabled: rng.gen_bool(0.75),
        session_compaction_trigger_messages: rng.gen_range(8..=24),
        session_compaction_keep_tail_messages: rng.gen_range(2..=8),
        // Held at the default rather than sampled: this harness never runs the
        // paired collector, and sampling the divergence threshold would vary a
        // knob that cannot affect its objective.
        compaction_pair_divergence_threshold: HsmRunnerConfig::default()
            .compaction_pair_divergence_threshold,
    }
}

#[derive(Deserialize)]
struct CandidateFile {
    candidates: Vec<HsmRunnerConfig>,
}

fn load_candidate_configs(path: &Path) -> anyhow::Result<Vec<HsmRunnerConfig>> {
    let text = read_text_file_limited(path, MAX_CANDIDATE_CONFIG_BYTES)
        .with_context(|| format!("read harness candidate file {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).context("parse candidate JSON")?;
    if let Ok(list) = serde_json::from_value::<Vec<HsmRunnerConfig>>(v.clone()) {
        return Ok(list);
    }
    let w: CandidateFile = serde_json::from_value(v)
        .context("expected [HsmRunnerConfig, ...] or {\"candidates\":[...]}")?;
    Ok(w.candidates)
}

fn promote(from: &Path, to: &Path) -> anyhow::Result<()> {
    fs::copy(from, to).with_context(|| format!("copy {} -> {}", from.display(), to.display()))?;
    println!(
        "Promoted harness config:\n  from {}\n  to   {}",
        from.display(),
        to.display()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_eval_env();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_meta_harness=info")),
        )
        .compact()
        .init();

    let top = TopCli::parse();

    match top.command {
        Some(Commands::Promote { from, to }) => {
            let dest = to.unwrap_or_else(|| PathBuf::from(DEFAULT_PROMOTE_TO));
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            return promote(&from, &dest);
        }
        None => run_search(top.search).await?,
    }

    Ok(())
}

fn resolve_eval_suites(cli: &SearchArgs) -> anyhow::Result<Vec<WeightedEvalSuite>> {
    let mut out = if let Some(ref spec) = cli.suites {
        parse_weighted_suites(spec).map_err(anyhow::Error::msg)?
    } else if let Some(name) = cli.suite.as_deref() {
        let tasks = eval_tasks_for_suite(name).map_err(anyhow::Error::msg)?;
        vec![WeightedEvalSuite {
            name: name.to_string(),
            weight: 1.0,
            tasks,
        }]
    } else {
        // Safer default for harness search: evaluate transfer across multiple suites.
        parse_weighted_suites("memory:1,tool:1,council:1").map_err(anyhow::Error::msg)?
    };
    for s in &mut out {
        filter_tasks(&mut s.tasks, cli.tasks.as_deref(), cli.limit);
        if s.tasks.is_empty() {
            anyhow::bail!("suite {:?} has no tasks after filters", s.name);
        }
    }
    Ok(out)
}

async fn run_search(cli: SearchArgs) -> anyhow::Result<()> {
    let suites = resolve_eval_suites(&cli)?;

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let run_dir = cli
        .out_dir
        .unwrap_or_else(|| PathBuf::from(format!("runs/run_{}", stamp)));
    fs::create_dir_all(&run_dir)?;

    let suite_names: Vec<String> = suites.iter().map(|s| s.name.clone()).collect();
    let suite_weights: Vec<f64> = suites.iter().map(|s| s.weight).collect();
    let total_tasks: usize = suites.iter().map(|s| s.tasks.len()).sum();
    let total_turns: usize = suites
        .iter()
        .map(|s| s.tasks.iter().map(|t| t.turns.len()).sum::<usize>())
        .sum();
    if total_tasks < cli.min_total_tasks && !cli.allow_small_sample {
        anyhow::bail!(
            "insufficient coverage: {} task(s) selected (< {} min). Use broader suites/tasks or pass --allow-small-sample for smoke runs.",
            total_tasks,
            cli.min_total_tasks
        );
    }

    println!(
        "Baselines for {} suite slice(s) — {} tasks, {} turns…",
        suites.len(),
        total_tasks,
        total_turns
    );

    let mut baseline_by_name: BTreeMap<String, RunnerMetrics> = BTreeMap::new();
    for ws in &suites {
        println!("  baseline | {} | {} tasks", ws.name, ws.tasks.len());
        let mut br = BaselineRunner::with_surface(LlmClient::new()?, RuntimeSurface::MetaHarness);
        let b = br.run(&ws.tasks).await;
        baseline_by_name.insert(ws.name.clone(), b);
    }

    fs::write(
        run_dir.join("baseline_by_suite.json"),
        serde_json::to_string_pretty(&baseline_by_name)?,
    )?;

    if suites.len() == 1 {
        let only = suites.first().unwrap();
        fs::write(
            run_dir.join("baseline_metrics.json"),
            serde_json::to_string_pretty(baseline_by_name.get(&only.name).unwrap())?,
        )?;
    }

    let config_path = cli.config.or_else(|| {
        std::env::var("HSM_META_HARNESS_CONFIG")
            .ok()
            .map(PathBuf::from)
    });

    let mut candidate_configs: Vec<(String, HsmRunnerConfig)> = Vec::new();
    if !cli.no_include_default {
        candidate_configs.push(("cand_000_default".to_string(), HsmRunnerConfig::default()));
    }

    if let Some(ref p) = config_path {
        let loaded = load_candidate_configs(p)?;
        for (idx, cfg) in loaded.into_iter().enumerate() {
            candidate_configs.push((format!("cand_{:03}_file", idx + 1), cfg));
        }
    } else {
        let mut rng = StdRng::seed_from_u64(cli.seed);
        for idx in 0..cli.candidates {
            candidate_configs.push((format!("cand_{:03}", idx + 1), sample_config(&mut rng)));
        }
    }

    let mut results = Vec::new();

    for (candidate_id, cfg) in candidate_configs {
        println!("Evaluating {} …", candidate_id);
        let cand_dir = run_dir.join(&candidate_id);
        fs::create_dir_all(&cand_dir)?;

        let reps = cli.bootstrap_runs.max(1);
        let mut per_suite: Vec<PerSuiteEvalSummary> = Vec::new();
        let mut rep_objectives = Vec::with_capacity(reps);
        let mut mean_kw = 0.0;
        let mut mean_rec = 0.0;
        let mut mean_rub = 0.0;
        let mut mean_pr = 0.0;
        let mut mean_lat = 0.0;
        let mut mean_kd = 0.0;
        let mut mean_rd = 0.0;
        let mut mean_rcd = 0.0;
        let mut mean_prd = 0.0;
        let mut mean_lr = 0.0;

        for rep in 0..reps {
            let mut w_sum = 0.0;
            let mut obj_acc = 0.0;
            let mut agg_kw = 0.0;
            let mut agg_rec = 0.0;
            let mut agg_rub = 0.0;
            let mut agg_pr = 0.0;
            let mut agg_lat = 0.0;
            let mut agg_kd = 0.0;
            let mut agg_rd = 0.0;
            let mut agg_rcd = 0.0;
            let mut agg_prd = 0.0;
            let mut agg_lr = 0.0;

            for ws in &suites {
                let baseline = baseline_by_name.get(&ws.name).expect("baseline for suite");
                let mut runner = HsmRunner::with_config_for_surface(
                    LlmClient::new()?,
                    cfg.clone(),
                    RuntimeSurface::MetaHarness,
                );
                if cli.trace {
                    runner.set_collect_traces(true);
                }
                let hsm = runner.run(&ws.tasks).await;
                let traces = if cli.trace {
                    runner.take_traces()
                } else {
                    Vec::new()
                };

                let report = compare(baseline, &hsm, &ws.tasks);
                let baseline_latency = baseline.avg_latency_ms().max(1.0);
                let latency_ratio_vs_baseline = hsm.avg_latency_ms() / baseline_latency;
                let obj = objective_score(ObjectiveScoreParams {
                    keyword_delta: report.improvement.keyword_score_delta,
                    recall_delta: report.improvement.recall_score_delta,
                    rubric_delta: report.improvement.rubric_composite_delta,
                    latency_ratio_vs_baseline,
                    kw_w: cli.objective_keyword_weight,
                    recall_w: cli.objective_recall_weight,
                    rubric_w: cli.objective_rubric_weight,
                    latency_penalty_w: cli.objective_latency_penalty,
                });

                let w = ws.weight;
                w_sum += w;
                obj_acc += w * obj;
                agg_kw += w * hsm.avg_keyword_score();
                agg_rec += w * hsm.avg_recall_score();
                agg_rub += w * hsm.avg_rubric_composite();
                agg_pr += w * hsm.rubric_pass_rate();
                agg_lat += w * hsm.avg_latency_ms();
                agg_kd += w * report.improvement.keyword_score_delta;
                agg_rd += w * report.improvement.recall_score_delta;
                agg_rcd += w * report.improvement.rubric_composite_delta;
                agg_prd += w * report.improvement.rubric_pass_rate_delta;
                agg_lr += w * latency_ratio_vs_baseline;

                let suite_summary = PerSuiteEvalSummary {
                    suite_name: ws.name.clone(),
                    weight: w,
                    task_count: ws.tasks.len(),
                    hsm_avg_keyword_score: hsm.avg_keyword_score(),
                    hsm_avg_recall_score: hsm.avg_recall_score(),
                    hsm_avg_rubric_composite: hsm.avg_rubric_composite(),
                    hsm_rubric_pass_rate: hsm.rubric_pass_rate(),
                    hsm_avg_latency_ms: hsm.avg_latency_ms(),
                    keyword_delta_vs_baseline: report.improvement.keyword_score_delta,
                    recall_delta_vs_baseline: report.improvement.recall_score_delta,
                    rubric_composite_delta: report.improvement.rubric_composite_delta,
                    rubric_pass_rate_delta: report.improvement.rubric_pass_rate_delta,
                    latency_ratio_vs_baseline,
                    objective_score: obj,
                    verdict: report.verdict.clone(),
                };
                if rep == 0 {
                    per_suite.push(suite_summary);
                }

                if rep == 0 {
                    let suite_dir = cand_dir.join(&ws.name);
                    fs::create_dir_all(&suite_dir)?;
                    fs::write(
                        suite_dir.join("hsm_metrics.json"),
                        serde_json::to_string_pretty(&hsm)?,
                    )?;
                    fs::write(
                        suite_dir.join("comparison_report.json"),
                        serde_json::to_string_pretty(&report)?,
                    )?;
                    write_turn_metrics_jsonl(&suite_dir.join("turns_hsm.jsonl"), &hsm.turns)?;
                    write_turn_metrics_jsonl(
                        &suite_dir.join("turns_baseline.jsonl"),
                        &baseline.turns,
                    )?;
                    if cli.trace && !traces.is_empty() {
                        write_jsonl(&suite_dir.join("hsm_trace.jsonl"), &traces)?;
                    }
                }
            }

            let inv = if w_sum > 0.0 { 1.0 / w_sum } else { 0.0 };
            rep_objectives.push(obj_acc * inv);
            mean_kw += agg_kw * inv;
            mean_rec += agg_rec * inv;
            mean_rub += agg_rub * inv;
            mean_pr += agg_pr * inv;
            mean_lat += agg_lat * inv;
            mean_kd += agg_kd * inv;
            mean_rd += agg_rd * inv;
            mean_rcd += agg_rcd * inv;
            mean_prd += agg_prd * inv;
            mean_lr += agg_lr * inv;
        }

        let rep_inv = 1.0 / reps as f64;
        let objective_mean = rep_objectives.iter().sum::<f64>() * rep_inv;
        let objective_stddev = if reps > 1 {
            let var = rep_objectives
                .iter()
                .map(|v| {
                    let d = *v - objective_mean;
                    d * d
                })
                .sum::<f64>()
                / (reps as f64 - 1.0);
            var.sqrt()
        } else {
            0.0
        };
        let objective_ci95_lower =
            objective_mean - 1.96 * (objective_stddev / (reps as f64).sqrt());
        let winner_eligible = if !cli.no_require_positive_ci {
            objective_ci95_lower > 0.0
        } else {
            true
        };

        let result = CandidateResult {
            candidate_id: candidate_id.clone(),
            config: cfg,
            avg_keyword_score: mean_kw * rep_inv,
            avg_recall_score: mean_rec * rep_inv,
            avg_rubric_composite: mean_rub * rep_inv,
            rubric_pass_rate: mean_pr * rep_inv,
            avg_latency_ms: mean_lat * rep_inv,
            keyword_delta_vs_baseline: mean_kd * rep_inv,
            recall_delta_vs_baseline: mean_rd * rep_inv,
            rubric_composite_delta: mean_rcd * rep_inv,
            rubric_pass_rate_delta: mean_prd * rep_inv,
            latency_ratio_vs_baseline: mean_lr * rep_inv,
            objective_score: objective_mean,
            objective_stddev,
            objective_ci95_lower,
            bootstrap_runs: reps,
            winner_eligible,
            verdict: if per_suite.len() == 1 {
                per_suite[0].verdict.clone()
            } else {
                format!(
                    "Multi-suite aggregate [{}] — see per_suite.json",
                    suite_names.join(", ")
                )
            },
            per_suite: per_suite.clone(),
        };

        fs::write(
            cand_dir.join("candidate_result.json"),
            serde_json::to_string_pretty(&result)?,
        )?;
        fs::write(
            cand_dir.join("per_suite.json"),
            serde_json::to_string_pretty(&per_suite)?,
        )?;

        // Single-suite layouts: mirror suite dir at candidate root (backward compatible).
        if suites.len() == 1 {
            let src = cand_dir.join(&suites[0].name);
            for f in [
                "hsm_metrics.json",
                "comparison_report.json",
                "turns_hsm.jsonl",
                "turns_baseline.jsonl",
            ] {
                let p = src.join(f);
                if p.exists() {
                    fs::copy(&p, cand_dir.join(f))?;
                }
            }
            if cli.trace {
                let t = src.join("hsm_trace.jsonl");
                if t.exists() {
                    fs::copy(&t, cand_dir.join("hsm_trace.jsonl"))?;
                }
            }
        }
        results.push(result);
    }

    results.sort_by(|a, b| {
        finite_score(b.objective_ci95_lower)
            .total_cmp(&finite_score(a.objective_ci95_lower))
            .then_with(|| {
                finite_score(b.objective_score).total_cmp(&finite_score(a.objective_score))
            })
    });

    fs::write(
        run_dir.join("leaderboard.json"),
        serde_json::to_string_pretty(&results)?,
    )?;

    let mut frontier = pareto_frontier(&results);
    frontier.sort_by(|a, b| {
        finite_score(b.keyword_delta_vs_baseline)
            .total_cmp(&finite_score(a.keyword_delta_vs_baseline))
            .then_with(|| {
                finite_score(b.recall_delta_vs_baseline)
                    .total_cmp(&finite_score(a.recall_delta_vs_baseline))
            })
            .then_with(|| {
                finite_score(b.rubric_composite_delta)
                    .total_cmp(&finite_score(a.rubric_composite_delta))
            })
            .then_with(|| {
                finite_score(a.latency_ratio_vs_baseline)
                    .total_cmp(&finite_score(b.latency_ratio_vs_baseline))
            })
    });

    let pareto_export = ParetoFrontierExport {
        maximize: [
            "keyword_delta_vs_baseline",
            "recall_delta_vs_baseline",
            "rubric_composite_delta",
        ],
        minimize: ["latency_ratio_vs_baseline"],
        count: frontier.len(),
        points: frontier
            .iter()
            .map(|c| ParetoPoint {
                candidate_id: c.candidate_id.clone(),
                keyword_delta_vs_baseline: c.keyword_delta_vs_baseline,
                recall_delta_vs_baseline: c.recall_delta_vs_baseline,
                rubric_composite_delta: c.rubric_composite_delta,
                latency_ratio_vs_baseline: c.latency_ratio_vs_baseline,
                avg_latency_ms: c.avg_latency_ms,
                objective_score: c.objective_score,
            })
            .collect(),
    };
    fs::write(
        run_dir.join("pareto_frontier.json"),
        serde_json::to_string_pretty(&pareto_export)?,
    )?;

    println!("\nTop candidates by CI95 lower bound (tiebreak: objective score):");
    for c in results.iter().take(5) {
        println!(
            "{} | objective {:+.3} | ci95_lb {:+.3} | rubric Δ {:+.3} | keyword Δ {:+.3} | recall Δ {:+.3} | latency x{:.2}",
            c.candidate_id,
            c.objective_score,
            c.objective_ci95_lower,
            c.rubric_composite_delta,
            c.keyword_delta_vs_baseline,
            c.recall_delta_vs_baseline,
            c.latency_ratio_vs_baseline,
        );
    }
    let best = results
        .iter()
        .find(|c| c.winner_eligible)
        .or_else(|| results.first());
    if let Some(best) = best {
        println!(
            "\nBest candidate: {} (objective {:+.3}, ci95_lb {:+.3}, rubric Δ {:+.3}, keyword Δ {:+.3}, latency x{:.2})",
            best.candidate_id,
            best.objective_score,
            best.objective_ci95_lower,
            best.rubric_composite_delta,
            best.keyword_delta_vs_baseline,
            best.latency_ratio_vs_baseline
        );
        if best.winner_eligible {
            fs::write(
                run_dir.join("best_config.json"),
                serde_json::to_string_pretty(&best.config)?,
            )?;
        } else {
            eprintln!(
                "warning: no candidate cleared confidence gate; best_config.json not written (use --no-require-positive-ci to force)"
            );
        }
    }

    let manifest = RunManifest::new(RunManifestParams {
        harness: "hsm_meta_harness".to_string(),
        run_dir: run_dir.clone(),
        suites: suite_names.clone(),
        suite_weights: Some(suite_weights.clone()),
        tasks_filter: cli.tasks.clone(),
        task_count: total_tasks,
        turn_count: total_turns,
        parent_run_id: std::env::var("HSM_PARENT_RUN_ID").ok(),
        rel_paths: ArtifactPaths {
            manifest: "manifest.json".into(),
            turns_baseline_jsonl: Some("<candidate>/<suite>/turns_baseline.jsonl".into()),
            turns_hsm_jsonl: Some("<candidate>/<suite>/turns_hsm.jsonl".into()),
            hsm_trace_jsonl: if cli.trace {
                Some("<candidate>/<suite>/hsm_trace.jsonl".into())
            } else {
                None
            },
            comparison_json: Some("<candidate>/<suite>/comparison_report.json".into()),
            per_suite_json: Some("<candidate>/per_suite.json".into()),
        },
    });
    write_manifest(&run_dir, &manifest)?;

    if !cli.no_write_runs_index {
        if let Some(best) = best {
            let idx_path = default_runs_index(&run_dir);
            let line = serde_json::json!({
                "harness": "hsm_meta_harness",
                "run_dir": run_dir.display().to_string(),
                "created_unix": manifest.created_unix,
                "git_commit": manifest.git_commit,
                "best_candidate": best.candidate_id,
                "objective_score": best.objective_score,
                "objective_ci95_lower": best.objective_ci95_lower,
                "winner_eligible": best.winner_eligible,
                "suites": suite_names,
            });
            append_runs_index(&idx_path, &line)?;
            if let Ok(db) = std::env::var("HSM_RUNS_SQLITE") {
                if let Err(e) = sync_index_line_to_sqlite(std::path::Path::new(&db), &line) {
                    eprintln!("warning: HSM_RUNS_SQLITE sync failed: {}", e);
                }
            }
        }
    }

    println!(
        "\nPareto frontier ({} points; kw/recall/rubric Δ ↑, latency ratio ↓):",
        frontier.len()
    );
    for c in &frontier {
        println!(
            "  {} | kw Δ {:+.3} | recall Δ {:+.3} | rubric Δ {:+.3} | latency x{:.2}",
            c.candidate_id,
            c.keyword_delta_vs_baseline,
            c.recall_delta_vs_baseline,
            c.rubric_composite_delta,
            c.latency_ratio_vs_baseline
        );
    }

    println!("Artifacts written to {}", run_dir.display());

    Ok(())
}

fn read_text_file_limited(path: &Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(fs::read_to_string(path)?)
}

fn finite_score(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}
