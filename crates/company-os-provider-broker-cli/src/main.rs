//! Typed process adapter for the Company OS provider broker.
//!
//! The signed run-capability grant, credential isolation, provider selection,
//! and ACP/MCP wire behavior remain owned by the broker implementation. This
//! binary is deliberately narrow: it validates the admitted invocation
//! shapes and forwards the exact argv/stdin/stdout/stderr contract to that
//! implementation. The command runner owns policy admission and receipts
//! around this process.

use anyhow::{bail, Context, Result};
use std::env;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const IMPLEMENTATION_RELATIVE_PATH: &str = "scripts/provider-broker-implementation";

fn main() {
    match run() {
        Ok(status) => std::process::exit(status),
        Err(error) => {
            eprintln!("company-os-provider-broker-cli: {error:#}");
            std::process::exit(64);
        }
    }
}

fn run() -> Result<i32> {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    validate_arguments(&args)?;

    let root = repository_root()?;
    let implementation = root.join(IMPLEMENTATION_RELATIVE_PATH);
    if !implementation.is_file() {
        bail!(
            "provider broker implementation does not exist: {}",
            implementation.display()
        );
    }

    let status = Command::new("/bin/bash")
        .arg(&implementation)
        .args(&args)
        .current_dir(&root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| {
            format!(
                "spawn provider broker implementation {}",
                implementation.display()
            )
        })?;
    Ok(status.code().unwrap_or(1))
}

fn repository_root() -> Result<PathBuf> {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .context("repository root must exist")
}

fn validate_arguments(args: &[OsString]) -> Result<()> {
    let matches = match args {
        [provider_flag, _, protocol_flag, protocol]
            if is(provider_flag, "--provider") && is(protocol_flag, "--protocol") =>
        {
            is(protocol, "acp") || (is(protocol, "tui") && is(&args[1], "omp"))
        }
        [readiness_flag, _, model_flag, _]
            if is(readiness_flag, "--readiness") && is(model_flag, "--model") =>
        {
            true
        }
        [batch_flag, _, models_flag, _]
            if is(batch_flag, "--readiness-batch") && is(models_flag, "--models") =>
        {
            true
        }
        [mcp_flag] if is(mcp_flag, "--mcp") => true,
        _ => false,
    };
    if !matches {
        bail!(
            "unsupported provider broker invocation; expected --provider <provider> --protocol acp, --provider omp --protocol tui, --readiness <provider> --model <model>, --readiness-batch <provider> --models <csv>, or --mcp"
        );
    }
    Ok(())
}

fn is(value: &OsStr, expected: &str) -> bool {
    value == OsStr::new(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn accepts_each_admitted_broker_mode() {
        for invocation in [
            args(&["--provider", "omp", "--protocol", "acp"]),
            args(&["--provider", "omp", "--protocol", "tui"]),
            args(&["--mcp"]),
            args(&["--readiness", "omp", "--model", "openai-codex/gpt-5.5"]),
            args(&[
                "--readiness-batch",
                "claude-code",
                "--models",
                "claude-opus-4-7,claude-fable-5",
            ]),
        ] {
            assert!(validate_arguments(&invocation).is_ok(), "{invocation:?}");
        }
    }

    #[test]
    fn rejects_unregistered_or_non_acp_invocations() {
        for invocation in [
            args(&[]),
            args(&["--provider", "omp", "--protocol", "http"]),
            args(&["--provider", "omp"]),
            args(&["--mcp", "unexpected"]),
            args(&["--readiness", "omp", "--model"]),
        ] {
            assert!(validate_arguments(&invocation).is_err(), "{invocation:?}");
        }
    }
}
