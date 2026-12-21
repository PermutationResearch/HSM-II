//! Run with no arguments for frozen fixtures, or pass a JSON array of labeled fixtures.
use std::{env, fs};

use hsm_agent_transport::{
    builtin_task_aware_compression_fixtures, evaluate_task_aware_compression,
    CompressionEvalBudget, CompressionEvalFixture,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let fixtures: Vec<CompressionEvalFixture> = match args.next() {
        Some(path) => serde_json::from_str(&fs::read_to_string(path)?)?,
        None => builtin_task_aware_compression_fixtures(),
    };
    if args.next().is_some() {
        return Err("usage: task_aware_compression_eval [labeled-fixtures.json]".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let report = runtime.block_on(evaluate_task_aware_compression(
        &fixtures,
        CompressionEvalBudget::default(),
    ))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
