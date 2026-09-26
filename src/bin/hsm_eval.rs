//! hsm-eval — Comparative evaluation: HSM-II vs vanilla LLM baseline.
//!
//! Usage:
//!   hsm-eval                         # Run full suite (20 tasks)
//!   hsm-eval --tasks se              # Run only software engineering tasks
//!   hsm-eval --json results.json     # Export comparison JSON (per suite + combined)
//!   hsm-eval --artifacts runs/foo    # manifest + JSONL turns + optional traces

use std::path::{Path, PathBuf};

use clap::Parser;
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

use rusqlite::Connection;

use hyper_stigmergy::eval::{
    self, append_runs_index, calibration_report, compare, default_runs_index, eval_tasks_for_suite,
    filter_tasks, ingest_json_file, init_eval_env, load_gold_labels, parse_weighted_suites,
    sync_index_line_to_sqlite, write_compaction_failure_pairs, write_jsonl, write_manifest,
    write_turn_metrics_jsonl, ArtifactPaths, BaselineRunner, BipartiteMemoryGraph,
    CompactionFailurePair, ComparisonReport, EvalTask, HsmRunner, HsmRunnerConfig, RunManifest,
    RunManifestParams, RunnerMetrics, WeightedEvalSuite,
};
use hyper_stigmergy::eval::{init_memory_graph_sqlite_schema, upsert_memory_graph_sqlite};
use hyper_stigmergy::llm::client::LlmClient;

const MAX_EVAL_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_COMPACTION_PAIR_ARTIFACT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Parser)]
#[command(name = "hsm-eval")]
#[command(about = "Comparative evaluation harness: HSM-II vs baseline LLM")]
struct Cli {
    #[arg(long)]
    tasks: Option<String>,

    /// Keep only tasks whose `EvalTask.domain` equals this (e.g. `software_engineering`, `data_science`).
    #[arg(long)]
    task_domain: Option<String>,

    #[arg(long)]
    json: Option<PathBuf>,

    /// Load HSM harness JSON (`HsmRunnerConfig`). CLI memory flags override fields after load.
    #[arg(long)]
    hsm_config: Option<PathBuf>,

    /// Ablation: disable cross-session memory injection (beliefs still accumulate).
    #[arg(long, default_value_t = false)]
    hsm_no_memory: bool,

    #[arg(long)]
    hsm_context_top_k: Option<usize>,

    #[arg(long)]
    hsm_context_budget: Option<usize>,

    #[arg(long)]
    hsm_belief_threshold: Option<f64>,

    #[arg(long)]
    hsm_summary_threshold: Option<f64>,

    /// Max lines for aggregate injected recall block (memdir `MEMORY.md` parity).
    #[arg(long)]
    hsm_memory_max_lines: Option<usize>,

    /// Max bytes for that block (UTF-8).
    #[arg(long)]
    hsm_memory_max_bytes: Option<usize>,

    /// Disable in-session snip / `<compact_boundary>` folding.
    #[arg(long, default_value_t = false)]
    hsm_no_session_compaction: bool,

    #[arg(long)]
    hsm_compaction_trigger_messages: Option<usize>,

    #[arg(long)]
    hsm_compaction_keep_tail: Option<usize>,

    /// Run the ACON paired collector and write `CompactionFailurePair` evidence
    /// to this path (bead hsm-ogts).
    ///
    /// This is the producer for the learned-guideline loop: the same tasks run
    /// twice, once with session compaction off and once on, and every turn the
    /// full-context run passed while the compacted run failed becomes a pair.
    /// Without it nothing ever emits the artifact, so the whole surface —
    /// ingest, replay, adoption — sits dormant no matter how well it is tested.
    ///
    /// Overrides `--hsm-no-session-compaction`, which is meaningless here: the
    /// paired run needs one of each.
    #[arg(long, value_name = "PATH")]
    hsm_compaction_pairs_out: Option<PathBuf>,

    /// Ingest the emitted compaction-pair artifact as governed proposals for
    /// this Company OS tenant. Requires `HSM_COMPANY_OS_DATABASE_URL` or
    /// `DATABASE_URL`, and is valid only with `--hsm-compaction-pairs-out`.
    #[arg(long, value_name = "UUID", requires = "hsm_compaction_pairs_out")]
    hsm_compaction_company_id: Option<Uuid>,

    /// After HSM run, write bipartite entity–fact JSON (`<artifacts>/<suite>/memory_graph.json`, or `memory_graph_<suite>.json` without `--artifacts`).
    #[arg(long, default_value_t = false)]
    memory_graph: bool,

    /// Upsert the same bipartite graph into SQLite (runs after eval; use with `--trace` to include `retrieval_turn` / `ranked_belief` facts). Relative paths resolve from cwd.
    #[arg(long)]
    memory_graph_sqlite: Option<PathBuf>,

    /// Load `memory_graph.json` into a SQLite DB and exit (no LLM run). Use with `--memory-graph-json` and `--memory-graph-sqlite-out`.
    #[arg(long)]
    memory_graph_json: Option<PathBuf>,

    /// Output DB path for `--memory-graph-json` ingest-only mode.
    #[arg(long)]
    memory_graph_sqlite_out: Option<PathBuf>,

    #[arg(long)]
    baseline_only: bool,

    #[arg(long)]
    hsm_only: bool,

    #[arg(long)]
    limit: Option<usize>,

    /// Compounding benchmark: run the full task set this many times in sequence on
    /// ONE persistent HSM-II runner (epoch 1 = cold, later epochs warm). Skips the
    /// baseline A/B path; writes `compounding.json` + `compounding.csv`.
    #[arg(long)]
    compounding: Option<usize>,

    /// With `--compounding N`: drive a real `EnhancedPersonalAgent` (the path that
    /// calls SkillBank::distill_from_experiences) instead of the frozen-skill eval
    /// runner. This is the only mode where `skill_count` can grow across epochs.
    #[arg(long, default_value_t = false)]
    compounding_agent: bool,

    /// HSMII home for `--compounding-agent` (default: standard resolved home).
    #[arg(long)]
    hsmii_home: Option<PathBuf>,

    /// Ablation: with `--compounding-agent`, disable the DKS theory layer
    /// (`config.enable_dks = false`). Dream/autodream is already off unless
    /// `HSM_AUTODREAM=1`. Compare a `--ablate-theory` run against a default run
    /// to measure whether DKS is load-bearing for skill growth, or inert.
    #[arg(long, default_value_t = false)]
    ablate_theory: bool,

    /// Ablation: with `--compounding-agent`, disable Council deliberation
    /// (`config.enable_council = false`). Compare an `--ablate-council` run
    /// against a default run to measure whether multi-agent coordination is
    /// load-bearing for outcomes, or inert (same method as `--ablate-theory`).
    #[arg(long, default_value_t = false)]
    ablate_council: bool,

    #[arg(short, long)]
    verbose: bool,

    #[arg(long)]
    suite: Option<String>,

    #[arg(long)]
    suites: Option<String>,

    #[arg(long)]
    artifacts: Option<PathBuf>,

    #[arg(long, default_value_t = false)]
    trace: bool,

    #[arg(long)]
    gold: Option<PathBuf>,

    /// Skip appending to `runs/runs_index.jsonl` (on by default). A plain bool
    /// field with `default_value_t = true` cannot be disabled via clap's
    /// `ArgAction::SetTrue`, so this is a negated opt-out flag instead.
    #[arg(long, default_value_t = false)]
    no_write_runs_index: bool,
}

fn resolve_suites(cli: &Cli) -> anyhow::Result<Vec<WeightedEvalSuite>> {
    let mut out = if let Some(ref spec) = cli.suites {
        parse_weighted_suites(spec).map_err(anyhow::Error::msg)?
    } else {
        let name = cli.suite.as_deref().unwrap_or("full").to_string();
        let tasks = eval_tasks_for_suite(&name).map_err(anyhow::Error::msg)?;
        vec![WeightedEvalSuite {
            name,
            weight: 1.0,
            tasks,
        }]
    };
    for s in &mut out {
        // Apply the --tasks id-prefix filter now, but defer --limit (passed
        // as `None` here) until after --task-domain below. Truncating first
        // could drop every task of the requested domain, then fail with
        // "suite empty" even though the domain has plenty of matches.
        filter_tasks(&mut s.tasks, cli.tasks.as_deref(), None);
        if s.tasks.is_empty() {
            anyhow::bail!("suite {:?} empty after filters", s.name);
        }
    }
    if let Some(ref dom) = cli.task_domain {
        let dom = dom.trim();
        if dom.is_empty() {
            anyhow::bail!("--task-domain must not be empty");
        }
        for s in &mut out {
            s.tasks.retain(|t| t.domain == dom);
            if s.tasks.is_empty() {
                anyhow::bail!("suite {:?} empty after --task-domain {:?}", s.name, dom);
            }
        }
    }
    if let Some(n) = cli.limit {
        for s in &mut out {
            s.tasks.truncate(n);
            if s.tasks.is_empty() {
                anyhow::bail!("suite {:?} empty after --limit {}", s.name, n);
            }
        }
    }
    Ok(out)
}

fn hsm_runner_config(cli: &Cli) -> anyhow::Result<HsmRunnerConfig> {
    let mut cfg = if let Some(ref path) = cli.hsm_config {
        let text = read_text_file_limited(path, MAX_EVAL_CONFIG_BYTES)
            .map_err(|e| anyhow::anyhow!("read {}: {}", path.display(), e))?;
        serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!("parse HSM config {}: {}", path.display(), e))?
    } else {
        HsmRunnerConfig::default()
    };
    if cli.hsm_no_memory {
        cfg.inject_memory_context = false;
    }
    if let Some(k) = cli.hsm_context_top_k {
        cfg.context_top_k = k;
    }
    if let Some(b) = cli.hsm_context_budget {
        cfg.context_char_budget = b;
    }
    if let Some(t) = cli.hsm_belief_threshold {
        cfg.context_score_threshold = t;
    }
    if let Some(t) = cli.hsm_summary_threshold {
        cfg.summary_score_threshold = t;
    }
    if let Some(n) = cli.hsm_memory_max_lines {
        cfg.memory_entrypoint_max_lines = n;
    }
    if let Some(n) = cli.hsm_memory_max_bytes {
        cfg.memory_entrypoint_max_bytes = n;
    }
    if cli.hsm_no_session_compaction {
        cfg.session_compaction_enabled = false;
    }
    if let Some(n) = cli.hsm_compaction_trigger_messages {
        cfg.session_compaction_trigger_messages = n;
    }
    if let Some(n) = cli.hsm_compaction_keep_tail {
        cfg.session_compaction_keep_tail_messages = n;
    }
    Ok(cfg)
}

fn read_text_file_limited(path: &Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_eval_env();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_eval=info")),
        )
        .compact()
        .init();

    let cli = Cli::parse();

    if let Some(ref json_path) = cli.memory_graph_json {
        let db_out = cli.memory_graph_sqlite_out.as_ref().ok_or_else(|| {
            anyhow::anyhow!("--memory-graph-sqlite-out is required with --memory-graph-json")
        })?;
        ingest_json_file(db_out, json_path)?;
        println!("Ingested {} → {}", json_path.display(), db_out.display());
        return Ok(());
    }

    let hsm_cfg = hsm_runner_config(&cli)?;
    let suites = resolve_suites(&cli)?;

    let suite_names: Vec<String> = suites.iter().map(|s| s.name.clone()).collect();
    let suite_weights: Vec<f64> = suites.iter().map(|s| s.weight).collect();
    let total_tasks: usize = suites.iter().map(|s| s.tasks.len()).sum();
    let total_turns: usize = suites
        .iter()
        .map(|s| s.tasks.iter().map(|t| t.turns.len()).sum::<usize>())
        .sum();

    println!("\n╔══════════════════════════════════════════════════════════╗");
    println!("║         HSM-II Comparative Evaluation Harness           ║");
    println!("╠══════════════════════════════════════════════════════════╣");
    println!("║  Suites: {:<47}║", suite_names.join(", "));
    println!(
        "║  Tasks: {:>3}                                              ║",
        total_tasks
    );
    println!(
        "║  Total turns: {:>3}                                      ║",
        total_turns
    );
    println!("╚══════════════════════════════════════════════════════════╝\n");

    if LlmClient::new().is_err() {
        eprintln!("ERROR: Failed to initialize LLM client");
        eprintln!("Set oneof: OPENAI_API_KEY, ANTHROPIC_API_KEY, or OLLAMA_URL");
        std::process::exit(1);
    }

    if let Some(epochs) = cli.compounding {
        if epochs == 0 {
            anyhow::bail!("--compounding must be >= 1");
        }
        let mut tasks: Vec<EvalTask> = Vec::new();
        for ws in &suites {
            tasks.extend(ws.tasks.iter().cloned());
        }
        let model = hyper_stigmergy::eval::eval_llm_model_from_env();
        println!(
            "━━━ Compounding benchmark: {} epochs × {} tasks (persistent runner) ━━━",
            epochs,
            tasks.len()
        );
        let report = if cli.compounding_agent {
            let home = hyper_stigmergy::personal::resolve_hsmii_home(cli.hsmii_home.clone(), None);
            println!(
                "  driving EnhancedPersonalAgent (real distillation, cold-start + ephemeral) — home {}",
                home.display()
            );
            let mut agent =
                hyper_stigmergy::personal::EnhancedPersonalAgent::initialize_fresh(home).await?;
            if cli.ablate_theory {
                agent.config.enable_dks = false;
                println!(
                    "  ABLATION: DKS disabled (enable_dks=false); dream off unless HSM_AUTODREAM=1"
                );
            } else {
                println!(
                    "  theory layer: DKS={}, autodream={}",
                    agent.config.enable_dks,
                    std::env::var("HSM_AUTODREAM").unwrap_or_else(|_| "0".into())
                );
            }
            if cli.ablate_council {
                agent.config.enable_council = false;
                println!("  ABLATION: Council disabled (enable_council=false)");
            } else {
                println!("  coordination: Council={}", agent.config.enable_council);
            }
            hyper_stigmergy::eval::run_compounding_agent(&mut agent, &tasks, epochs, model).await
        } else {
            let mut runner = HsmRunner::with_config(LlmClient::new()?, hsm_cfg.clone());
            hyper_stigmergy::eval::run_compounding(&mut runner, &tasks, epochs, model).await
        };
        print!("{}", report.render_table());

        let json_path = cli
            .json
            .clone()
            .map(|p| p.with_file_name("compounding.json"))
            .unwrap_or_else(|| PathBuf::from("compounding.json"));
        let csv_path = json_path.with_file_name("compounding.csv");
        std::fs::write(&json_path, serde_json::to_string_pretty(&report)?)?;
        std::fs::write(&csv_path, report.to_csv())?;
        println!("\nWrote {} and {}", json_path.display(), csv_path.display());
        if let Some(ref root) = cli.artifacts {
            std::fs::create_dir_all(root)?;
            std::fs::write(
                root.join("compounding.json"),
                serde_json::to_string_pretty(&report)?,
            )?;
            std::fs::write(root.join("compounding.csv"), report.to_csv())?;
            // Persist the proof into the SAME runs index the workspace
            // eval-runs surface reads, so a compounding curve is a
            // first-class queryable artifact, not a loose file.
            let summary = serde_json::json!({
                "harness": if cli.compounding_agent {
                    "hsm-eval-compounding-agent"
                } else {
                    "hsm-eval-compounding"
                },
                "run_dir": root.display().to_string(),
                "created_unix": std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                "git_commit": hyper_stigmergy::eval::try_git_head(),
                "model": report.model,
                "epochs": report.epochs,
                "ablate_theory": cli.ablate_theory,
                "ablate_council": cli.ablate_council,
                "keyword_first": report.trend.quality_keyword.first,
                "keyword_last": report.trend.quality_keyword.last,
                "keyword_delta_pct": report.trend.quality_keyword.pct,
                "recall_delta_pct": report.trend.quality_recall.pct,
                "tokens_delta_pct": report.trend.cost_tokens.pct,
                "skill_first": report.trend.skill_growth.first,
                "skill_last": report.trend.skill_growth.last,
            });
            let idx = hyper_stigmergy::eval::default_runs_index(root);
            hyper_stigmergy::eval::append_runs_index(&idx, &summary)?;
            println!(
                "Artifacts: {} (indexed → {})",
                root.display(),
                idx.display()
            );
        }
        return Ok(());
    }

    let gold = if let Some(ref p) = cli.gold {
        Some(load_gold_labels(p)?)
    } else {
        None
    };

    let mut agg_baseline: Option<RunnerMetrics> = None;
    let mut agg_hsm: Option<RunnerMetrics> = None;
    let mut agg_tasks: Vec<EvalTask> = Vec::new();
    let mut per_suite_reports: Vec<(String, ComparisonReport)> = Vec::new();

    let art_dir = cli.artifacts.clone();
    if let Some(ref root) = art_dir {
        std::fs::create_dir_all(root)?;
    }

    let compaction_ingest = if let Some(company_id) = cli.hsm_compaction_company_id {
        let database_url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .map_err(|_| {
                anyhow::anyhow!(
                    "--hsm-compaction-company-id requires HSM_COMPANY_OS_DATABASE_URL or DATABASE_URL"
                )
            })?;
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&database_url)
            .await?;
        Some((pool, company_id))
    } else {
        None
    };

    for ws in &suites {
        println!(
            "━━━ Suite: {} ({} tasks, weight {}) ━━━",
            ws.name,
            ws.tasks.len(),
            ws.weight
        );

        let baseline_metrics = if !cli.hsm_only {
            println!("  Baseline…");
            let mut runner = BaselineRunner::new(LlmClient::new()?);
            let m = runner.run(&ws.tasks).await;
            println!(
                "    {} turns | {:.1}% kw | {} tokens",
                m.turns.len(),
                m.avg_keyword_score() * 100.0,
                m.total_tokens()
            );
            Some(m)
        } else {
            None
        };

        // Persist turns_baseline.jsonl as soon as the baseline metrics exist,
        // independent of whether the HSM pass below runs directly, via the
        // paired collector, or not at all (`--baseline-only`). It used to be
        // nested inside the "HSM ran directly" branch only, so
        // `--baseline-only --artifacts` never wrote it even though the
        // manifest always claims the path exists.
        if let Some(ref root) = art_dir {
            if let Some(ref b) = baseline_metrics {
                let sd = root.join(&ws.name);
                std::fs::create_dir_all(&sd)?;
                write_turn_metrics_jsonl(&sd.join("turns_baseline.jsonl"), &b.turns)?;
            }
        }

        // ── ACON paired collector (hsm-ogts) ──────────────────────────────
        // Runs before the ordinary HSM pass and returns its compacted metrics,
        // so enabling the collector costs one extra full-context run rather
        // than duplicating the whole suite. Two freshly constructed runners are
        // required: `run_compaction_pairs` asserts their configs differ only in
        // `session_compaction_enabled`, so a misconfigured pair cannot silently
        // yield empty evidence.
        let paired = if cli.baseline_only || cli.hsm_only {
            // `--baseline-only` / `--hsm-only` each mean run exactly one
            // configuration. The paired collector runs both configurations,
            // so letting it fire here would silently override either flag.
            None
        } else if let Some(out) = cli.hsm_compaction_pairs_out.as_ref() {
            println!("  HSM-II paired compaction collector…");
            let mut full_cfg = hsm_cfg.clone();
            full_cfg.session_compaction_enabled = false;
            let mut compacted_cfg = hsm_cfg.clone();
            compacted_cfg.session_compaction_enabled = true;

            let mut full = HsmRunner::with_config(LlmClient::new()?, full_cfg);
            let mut compacted = HsmRunner::with_config(LlmClient::new()?, compacted_cfg);
            let (_full_metrics, compacted_metrics, pairs) =
                HsmRunner::run_compaction_pairs(&mut full, &mut compacted, &ws.tasks).await;

            // Scope per suite the same way the other artifacts do, so running
            // several suites does not have them overwrite each other.
            let path = if suites.len() > 1 {
                let stem = out
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "compaction_pairs".to_string());
                out.with_file_name(format!("{stem}_{}.json", ws.name))
            } else {
                out.clone()
            };
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            write_compaction_failure_pairs(&path, &pairs)?;
            // Ingestion consumes the serialized artifact, not the in-memory
            // producer value, so the real process boundary is exercised and a
            // malformed/truncated artifact cannot be mistaken for evidence.
            let artifact_text = read_text_file_limited(&path, MAX_COMPACTION_PAIR_ARTIFACT_BYTES)?;
            let artifact_pairs: Vec<CompactionFailurePair> = serde_json::from_str(&artifact_text)
                .map_err(|error| {
                anyhow::anyhow!("parse compaction pair artifact {}: {error}", path.display())
            })?;
            println!(
                "    {} compaction failure pair(s) -> {}",
                artifact_pairs.len(),
                path.display()
            );
            if let Some((pool, company_id)) = compaction_ingest.as_ref() {
                let proposals =
                    hyper_stigmergy::company_os::compaction_guidelines::ingest_failure_pairs(
                        pool,
                        *company_id,
                        &artifact_pairs,
                    )
                    .await?;
                println!(
                    "    {} governed compaction guideline proposal(s) ingested for company {}",
                    proposals.len(),
                    company_id
                );
            }
            Some(compacted_metrics)
        } else {
            None
        };

        // The paired collector already ran the compacted configuration, so its
        // metrics stand in for the ordinary HSM pass rather than running the
        // suite a third time.
        let hsm_metrics = if let Some(m) = paired {
            Some(m)
        } else if !cli.baseline_only {
            println!("  HSM-II…");
            let mut runner = HsmRunner::with_config(LlmClient::new()?, hsm_cfg.clone());
            if cli.trace {
                runner.set_collect_traces(true);
            }
            let m = runner.run(&ws.tasks).await;
            let traces = if cli.trace {
                runner.take_traces()
            } else {
                vec![]
            };

            let write_graph = cli.memory_graph || cli.memory_graph_sqlite.is_some();
            if write_graph {
                let mut graph =
                    BipartiteMemoryGraph::project_from_snapshot(&runner.export_memory_snapshot());
                if !traces.is_empty() {
                    graph.append_traces(&traces);
                }
                if cli.memory_graph {
                    let path = if let Some(ref root) = art_dir {
                        root.join(&ws.name).join("memory_graph.json")
                    } else {
                        PathBuf::from(format!("memory_graph_{}.json", ws.name))
                    };
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&path, serde_json::to_string_pretty(&graph)?)?;
                    eprintln!("    wrote bipartite memory graph → {}", path.display());
                }
                if let Some(ref dbpath) = cli.memory_graph_sqlite {
                    let mut conn = Connection::open(dbpath)?;
                    init_memory_graph_sqlite_schema(&conn)?;
                    upsert_memory_graph_sqlite(&mut conn, &graph)?;
                    eprintln!(
                        "    upserted bipartite memory graph (SQLite) → {}",
                        dbpath.display()
                    );
                }
            }
            println!(
                "    {} turns | {:.1}% kw | {} tokens",
                m.turns.len(),
                m.avg_keyword_score() * 100.0,
                m.total_tokens()
            );

            if let Some(ref root) = art_dir {
                // turns_baseline.jsonl and turns_hsm.jsonl are written
                // uniformly for every path that can produce baseline/hsm
                // metrics (see just after `baseline_metrics` above and just
                // after `hsm_metrics` below), so only the trace/calibration
                // artifacts that are specific to a directly-run HSM pass
                // belong here.
                let sd = root.join(&ws.name);
                std::fs::create_dir_all(&sd)?;
                if cli.trace && !traces.is_empty() {
                    write_jsonl(&sd.join("hsm_trace.jsonl"), &traces)?;
                }
                if let Some(ref g) = gold {
                    let cal = calibration_report(&m.turns, g);
                    std::fs::write(
                        sd.join("calibration.json"),
                        serde_json::to_string_pretty(&cal)?,
                    )?;
                    eprintln!(
                        "    calibration | {} labeled | agreement {:.1}%",
                        cal.labeled_turns,
                        cal.agreement_with_gold * 100.0
                    );
                }
            }

            if cli.verbose {
                print_turn_details(&m);
            }
            Some(m)
        } else {
            None
        };

        // Persist turns_hsm.jsonl for whichever path produced hsm_metrics —
        // a direct run or the paired compaction collector — so the paired
        // path no longer silently skips it while the manifest still lists it.
        if let Some(ref root) = art_dir {
            if let Some(ref h) = hsm_metrics {
                let sd = root.join(&ws.name);
                std::fs::create_dir_all(&sd)?;
                write_turn_metrics_jsonl(&sd.join("turns_hsm.jsonl"), &h.turns)?;
            }
        }

        if let (Some(ref b), Some(ref h)) = (&baseline_metrics, &hsm_metrics) {
            let report = compare(b, h, &ws.tasks);
            eval::print_report(&report);
            per_suite_reports.push((ws.name.clone(), report.clone()));

            match (&mut agg_baseline, &mut agg_hsm) {
                (None, None) => {
                    let mut nb = RunnerMetrics::new("baseline");
                    nb.turns = b.turns.clone();
                    nb.total_duration_ms = b.total_duration_ms;
                    let mut nh = RunnerMetrics::new("hsm-ii");
                    nh.turns = h.turns.clone();
                    nh.total_duration_ms = h.total_duration_ms;
                    agg_baseline = Some(nb);
                    agg_hsm = Some(nh);
                    agg_tasks = ws.tasks.clone();
                }
                (Some(cb), Some(ch)) => {
                    cb.turns.extend(b.turns.iter().cloned());
                    ch.turns.extend(h.turns.iter().cloned());
                    cb.total_duration_ms += b.total_duration_ms;
                    ch.total_duration_ms += h.total_duration_ms;
                    agg_tasks.extend(ws.tasks.clone());
                }
                _ => {}
            }

            if let Some(ref path) = cli.json {
                let base = path.file_stem().and_then(|s| s.to_str()).unwrap_or("eval");
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("json");
                let jp = path.with_file_name(format!("{}_{}.{}", base, ws.name, ext));
                std::fs::write(&jp, serde_json::to_string_pretty(&report)?)?;
                println!("Exported {}", jp.display());
            }

            if let Some(ref root) = art_dir {
                let sd = root.join(&ws.name);
                std::fs::write(
                    sd.join("comparison_report.json"),
                    serde_json::to_string_pretty(&report)?,
                )?;
                std::fs::write(
                    sd.join("baseline_metrics.json"),
                    serde_json::to_string_pretty(b)?,
                )?;
                std::fs::write(
                    sd.join("hsm_metrics.json"),
                    serde_json::to_string_pretty(h)?,
                )?;
            }
        } else if let Some(ref b) = baseline_metrics {
            if cli.verbose {
                print_turn_details(b);
            }
        } else if let Some(ref h) = hsm_metrics {
            if cli.verbose {
                print_turn_details(h);
            }
        }
    }

    if suites.len() > 1 {
        if let (Some(ref b), Some(ref h)) = (&agg_baseline, &agg_hsm) {
            println!("\n━━━ Combined (all suites) ━━━");
            let report = compare(b, h, &agg_tasks);
            eval::print_report(&report);
            if let Some(ref path) = cli.json {
                let base = path.file_stem().and_then(|s| s.to_str()).unwrap_or("eval");
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("json");
                let comb = path.with_file_name(format!("{}_combined.{}", base, ext));
                std::fs::write(&comb, serde_json::to_string_pretty(&report)?)?;
                println!("Exported {}", comb.display());
            }
        }
    }

    if let Some(ref root) = art_dir {
        let manifest = RunManifest::new(RunManifestParams {
            harness: "hsm-eval".to_string(),
            run_dir: root.clone(),
            suites: suite_names.clone(),
            suite_weights: Some(suite_weights.clone()),
            tasks_filter: cli.tasks.clone(),
            task_count: total_tasks,
            turn_count: total_turns,
            parent_run_id: std::env::var("HSM_PARENT_RUN_ID").ok(),
            rel_paths: ArtifactPaths {
                manifest: "manifest.json".into(),
                // `--hsm-only` skips the baseline pass and `--baseline-only`
                // skips the HSM pass (paired or direct), so only claim the
                // path exists when that pass actually ran.
                turns_baseline_jsonl: if cli.hsm_only {
                    None
                } else {
                    Some("<suite>/turns_baseline.jsonl".into())
                },
                turns_hsm_jsonl: if cli.baseline_only {
                    None
                } else {
                    Some("<suite>/turns_hsm.jsonl".into())
                },
                hsm_trace_jsonl: if cli.trace {
                    Some("<suite>/hsm_trace.jsonl".into())
                } else {
                    None
                },
                comparison_json: Some("<suite>/comparison_report.json".into()),
                per_suite_json: None,
            },
        });
        write_manifest(root, &manifest)?;
        if !cli.no_write_runs_index {
            if let Some((name, rep)) = per_suite_reports.first() {
                let idx_path = default_runs_index(root);
                let line = serde_json::json!({
                    "harness": "hsm-eval",
                    "run_dir": root.display().to_string(),
                    "created_unix": manifest.created_unix,
                    "git_commit": manifest.git_commit,
                    "first_suite": name,
                    "keyword_delta": rep.improvement.keyword_score_delta,
                });
                append_runs_index(&idx_path, &line)?;
                if let Ok(db) = std::env::var("HSM_RUNS_SQLITE") {
                    if let Err(e) = sync_index_line_to_sqlite(std::path::Path::new(&db), &line) {
                        eprintln!("warning: HSM_RUNS_SQLITE sync failed: {}", e);
                    }
                }
            }
        }
        println!("Artifacts written to {}", root.display());
    }

    Ok(())
}

fn print_turn_details(metrics: &RunnerMetrics) {
    for turn in &metrics.turns {
        let recall_marker = if turn.requires_recall {
            " [RECALL]"
        } else {
            ""
        };
        println!(
            "  [{} T{}S{}{}] score={:.0}% tokens={} latency={}ms",
            turn.task_id,
            turn.turn_index,
            turn.session,
            recall_marker,
            turn.keyword_score * 100.0,
            turn.prompt_tokens + turn.completion_tokens,
            turn.latency_ms,
        );
        if let Some(ref err) = turn.error {
            println!("    ERROR: {}", err);
        }
    }
    println!();
}
