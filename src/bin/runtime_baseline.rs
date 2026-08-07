//! Emit the stable-Tokio runtime baseline evidence artifact (JSON).
//!
//! This is the measurement half of the structured-runtime promotion gate
//! (Task 19 / hsm-3c8): a candidate runtime is only comparable against a
//! recorded incumbent baseline. See docs/RUNTIME_BASELINE_AND_PROMOTION.md.
//!
//! Usage: runtime_baseline [--fast] [--repeats N] [--out PATH]

use hyper_stigmergy::harness::runtime_baseline::{
    run_baseline_for_runtime, BaselineConfig, RuntimeUnderTest,
};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config = if args.iter().any(|a| a == "--fast") {
        BaselineConfig::fast()
    } else {
        BaselineConfig::default()
    };
    let mut runtime = RuntimeUnderTest::TokioStable;
    let mut out_path: Option<String> = None;
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--out" => out_path = iter.next().cloned(),
            "--repeats" => {
                if let Some(n) = iter.next().and_then(|v| v.parse::<usize>().ok()) {
                    config.repeats = n.max(1);
                }
            }
            "--workers" => {
                if let Some(n) = iter.next().and_then(|v| v.parse::<usize>().ok()) {
                    config.workers = n.max(1);
                }
            }
            "--runtime" => {
                runtime = match iter.next().map(String::as_str) {
                    Some("tokio-stable") => RuntimeUnderTest::TokioStable,
                    Some("asupersync-candidate") => RuntimeUnderTest::AsupersyncCandidate,
                    Some(other) => {
                        eprintln!("unknown runtime: {other}");
                        std::process::exit(2);
                    }
                    None => {
                        eprintln!("--runtime requires a value");
                        std::process::exit(2);
                    }
                };
            }
            "--comparison-session" => {
                config.comparison_session_id = iter.next().cloned();
                if config
                    .comparison_session_id
                    .as_deref()
                    .is_none_or(str::is_empty)
                {
                    eprintln!("--comparison-session requires a non-empty opaque value");
                    std::process::exit(2);
                }
            }
            "--fast" => {}
            other => {
                eprintln!("unknown argument: {other}");
                eprintln!("usage: runtime_baseline [--fast] [--repeats N] [--workers N] [--runtime tokio-stable|asupersync-candidate] [--comparison-session ID] [--out PATH]");
                std::process::exit(2);
            }
        }
    }

    let evidence = run_baseline_for_runtime(&config, runtime)
        .await
        .unwrap_or_else(|error| {
            eprintln!("runtime evidence unavailable: {error}");
            std::process::exit(2);
        });
    let rendered = serde_json::to_string_pretty(&evidence).expect("evidence serializes");
    match &out_path {
        Some(path) => {
            std::fs::write(path, &rendered).unwrap_or_else(|e| {
                eprintln!("failed to write {path}: {e}");
                std::process::exit(1);
            });
            eprintln!(
                "{} evidence written to {path} (all_passed={}, divergent={:?})",
                evidence.runtime, evidence.all_passed, evidence.divergent_scenarios
            );
        }
        None => println!("{rendered}"),
    }
    if !evidence.all_passed {
        // Non-zero exit so CI and gate tooling cannot mistake a flaky or
        // failing baseline for comparison-valid evidence.
        std::process::exit(1);
    }
}
