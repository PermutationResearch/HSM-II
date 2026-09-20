use std::{env, fs};

use hsm_agent_transport::compare_observation_projection_policies;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let source = match args.next() {
        Some(path) => fs::read_to_string(path)?,
        None => built_in_fixture(),
    };
    let preview_bytes = args
        .next()
        .map(|value| value.parse::<usize>())
        .transpose()?
        .unwrap_or(512);
    let continuation_calls = args
        .next()
        .map(|value| value.parse::<usize>())
        .transpose()?
        .unwrap_or(3);
    let succeeded = args.next().map(|value| value != "failure").unwrap_or(false);
    let report = compare_observation_projection_policies(
        &source,
        preview_bytes,
        succeeded,
        continuation_calls,
    );
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn built_in_fixture() -> String {
    format!(
        "{}warning: unused import `Clock`\nerror[E0425]: cannot find value `deadline` in this scope\ntest result: FAILED. 17 passed; 1 failed\n",
        "compiling dependency without diagnostics\n".repeat(100)
    )
}
