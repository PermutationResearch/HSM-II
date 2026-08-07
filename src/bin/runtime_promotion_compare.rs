//! Fail-closed comparator for paired runtime evidence artifacts.

use std::path::Path;

use hyper_stigmergy::company_os::region_promotion_gate::evaluate_promotion;
use serde_json::Value;

fn read_json(path: &Path) -> Value {
    let raw = std::fs::read_to_string(path).unwrap_or_else(|error| {
        eprintln!("failed to read {}: {error}", path.display());
        std::process::exit(2);
    });
    serde_json::from_str(&raw).unwrap_or_else(|error| {
        eprintln!("failed to parse {} as JSON: {error}", path.display());
        std::process::exit(2);
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: runtime_promotion_compare BASELINE.json CANDIDATE.json");
        std::process::exit(2);
    }
    let baseline = read_json(Path::new(&args[0]));
    let candidate = read_json(Path::new(&args[1]));
    let verdict = evaluate_promotion(&baseline, &candidate);
    println!(
        "{}",
        serde_json::to_string_pretty(&verdict).expect("verdict serializes")
    );
    if !verdict.recommend_promotion {
        std::process::exit(1);
    }
}
