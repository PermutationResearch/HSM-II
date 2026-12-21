//! Measure the installed native CLI rather than a debug build or shell wrapper.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let binary = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("pass the release CLI path")?,
    );
    let binary = std::fs::canonicalize(binary)?;
    let started = Instant::now();
    if !Command::new(&binary)
        .arg("--help")
        .stdout(Stdio::null())
        .status()?
        .success()
    {
        return Err("native --help failed".into());
    }
    let first_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut samples = Vec::with_capacity(100);
    for _ in 0..100 {
        let started = Instant::now();
        let status = Command::new(&binary)
            .arg("--help")
            .stdout(Stdio::null())
            .status()?;
        if !status.success() {
            return Err("native --help failed".into());
        }
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "binary":binary,"binary_bytes":std::fs::metadata(&binary)?.len(),
            "first_help_ms":first_ms,"warm_samples":samples.len(),
            "warm_help_median_ms":samples[50],"warm_help_p95_ms":samples[94],
            "includes_process_spawn":true,
        }))?
    );
    Ok(())
}
