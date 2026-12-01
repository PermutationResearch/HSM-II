//! hsm-autoreason — Autoreason multi-agent refinement (Author → Strawman → B/AB → blind Borda).
//!
//! ```bash
//! cargo run -p hyper-stigmergy --bin hsm-autoreason -- --prompt "Design a minimal REST API for todos"
//! ```
//!
//! JSONL: each line JSON with `prompt`, `user`, or `task` string field (first match wins).

use std::path::PathBuf;

use clap::Parser;
use serde::Deserialize;
use tracing_subscriber::EnvFilter;

use hyper_stigmergy::eval::autoreason::{run_autoreason, AutoreasonConfig};
use hyper_stigmergy::eval::init_eval_env;
use hyper_stigmergy::llm::client::LlmClient;

const MAX_PROMPT_FILE_BYTES: u64 = 1024 * 1024;
const MAX_JSONL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(name = "hsm-autoreason")]
#[command(
    about = "Autoreason: adversarial loop + blind Borda judges (several LLM calls per round)"
)]
struct Cli {
    /// Task / user message (if not using --prompt-file / --jsonl)
    #[arg(long)]
    prompt: Option<String>,

    #[arg(long)]
    prompt_file: Option<PathBuf>,

    /// JSONL with a string field per line (see --jsonl-fields)
    #[arg(long)]
    jsonl: Option<PathBuf>,

    #[arg(long, default_value = "prompt,user,task")]
    jsonl_fields: String,

    #[arg(long, default_value_t = 1)]
    jsonl_limit: usize,

    #[arg(long, default_value_t = 2)]
    streak: u32,

    #[arg(long, default_value_t = 8)]
    max_rounds: u32,

    #[arg(long, default_value_t = 3)]
    judges: u32,

    /// Write full JSON result (rounds, tokens, final text)
    #[arg(long)]
    output_json: Option<PathBuf>,

    #[arg(long, default_value_t = false)]
    quiet: bool,
}

#[derive(Debug, Deserialize)]
struct JsonlRow {
    prompt: Option<String>,
    user: Option<String>,
    task: Option<String>,
}

fn extract_prompt(row: &JsonlRow, fields: &[&str]) -> Option<String> {
    for f in fields {
        match *f {
            "prompt" => {
                if let Some(ref s) = row.prompt {
                    return Some(s.clone());
                }
            }
            "user" => {
                if let Some(ref s) = row.user {
                    return Some(s.clone());
                }
            }
            "task" => {
                if let Some(ref s) = row.task {
                    return Some(s.clone());
                }
            }
            _ => {}
        }
    }
    None
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_eval_env();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_autoreason=info")),
        )
        .compact()
        .init();

    let cli = Cli::parse();

    if LlmClient::new().is_err() {
        eprintln!(
            "Configure one of: OPENAI_API_KEY, OPENROUTER_API_KEY, ANTHROPIC_API_KEY, OLLAMA_URL"
        );
        std::process::exit(1);
    }
    let client = LlmClient::new()?;
    let model = std::env::var("OLLAMA_MODEL")
        .or_else(|_| std::env::var("DEFAULT_LLM_MODEL"))
        .unwrap_or_else(|_| hyper_stigmergy::model_config::defaults::REMOTE_CHAT.to_string());

    let fields: Vec<&str> = cli.jsonl_fields.split(',').map(|s| s.trim()).collect();

    let mut jobs: Vec<String> = Vec::new();
    if let Some(ref p) = cli.prompt {
        jobs.push(p.clone());
    }
    if let Some(ref path) = cli.prompt_file {
        jobs.push(read_text_file_limited(path, MAX_PROMPT_FILE_BYTES)?);
    }
    if let Some(ref path) = cli.jsonl {
        let text = read_text_file_limited(path, MAX_JSONL_BYTES)?;
        let mut extracted = 0usize;
        for line in text.lines() {
            if extracted >= cli.jsonl_limit {
                break;
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let row: JsonlRow = serde_json::from_str(line)?;
            if let Some(s) = extract_prompt(&row, &fields) {
                jobs.push(s);
                extracted += 1;
            }
        }
    }

    if jobs.is_empty() {
        anyhow::bail!("Provide --prompt, --prompt-file, or --jsonl");
    }

    let cfg = AutoreasonConfig {
        convergence_streak: cli.streak,
        max_rounds: cli.max_rounds,
        num_judges: cli.judges,
        ..AutoreasonConfig::default()
    };

    for (i, task) in jobs.iter().enumerate() {
        eprintln!("━━━ Autoreason job {} / {} ━━━", i + 1, jobs.len());
        let out = run_autoreason(&client, &model, task, &cfg).await?;
        if !cli.quiet {
            println!("--- final ({}) ---", out.stop_reason);
            println!("{}", out.final_text);
            println!(
                "--- tokens: prompt {} completion {} | llm_calls {} | rounds {} ---",
                out.total_prompt_tokens,
                out.total_completion_tokens,
                out.llm_calls,
                out.rounds.len()
            );
        }
        if let Some(ref path) = cli.output_json {
            let p = if jobs.len() > 1 {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let file_name = match path.extension() {
                    Some(ext) => format!("{stem}_{i}.{}", ext.to_string_lossy()),
                    None => format!("{stem}_{i}"),
                };
                path.with_file_name(file_name)
            } else {
                path.clone()
            };
            std::fs::write(&p, serde_json::to_string_pretty(&out)?)?;
            eprintln!("wrote {}", p.display());
        }
    }

    Ok(())
}

fn read_text_file_limited(path: &std::path::Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}
