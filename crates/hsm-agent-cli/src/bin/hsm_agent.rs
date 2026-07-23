use std::{io, path::PathBuf, process::ExitCode, time::Duration};

use clap::{error::ErrorKind, Parser, ValueEnum};
use hsm_agent_cli::{run_streaming_json, write_synthetic_failure, HeadlessConfig};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputFormat {
    StreamingJson,
}

#[derive(Debug, Parser)]
#[command(name = "hsm-agent", about = "Headless HSM agent runtime adapter")]
struct Args {
    #[arg(long)]
    prompt: String,
    #[arg(long)]
    provider_base_url: String,
    #[arg(long)]
    model: String,
    /// Environment variable containing the bearer token. Tokens are never
    /// accepted as command-line values.
    #[arg(long)]
    api_key_env: Option<String>,
    #[arg(long)]
    session_id: Option<String>,
    /// Append-only durable provider evidence journal for this session.
    #[arg(long)]
    journal_path: PathBuf,
    #[arg(long)]
    system_prompt: Option<String>,
    #[arg(long, default_value_t = 120)]
    timeout_seconds: u64,
    #[arg(long, default_value_t = 3)]
    max_attempts: u32,
    #[arg(long, value_enum, default_value_t = OutputFormat::StreamingJson)]
    output_format: OutputFormat,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            let _ = error.print();
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            let session_id = default_session_id();
            let mut stdout = io::stdout().lock();
            let _ = write_synthetic_failure(&mut stdout, &session_id, &error.to_string());
            eprint!("{error}");
            return ExitCode::from(2);
        }
    };
    let session_id = args.session_id.unwrap_or_else(default_session_id);
    let mut stdout = io::stdout().lock();
    let result = async {
        let api_key =
            match args.api_key_env {
                Some(name) => Some(std::env::var(&name).map_err(|_| {
                    anyhow::anyhow!("API key environment variable {name:?} is unset")
                })?),
                None => None,
            };
        run_streaming_json(
            HeadlessConfig {
                provider_base_url: args.provider_base_url,
                api_key,
                model: args.model,
                request_timeout: Duration::from_secs(args.timeout_seconds.max(1)),
                max_attempts: args.max_attempts,
                system_prompt: args.system_prompt,
                journal_path: args.journal_path,
            },
            args.prompt,
            session_id.clone(),
            &mut stdout,
        )
        .await
    }
    .await;
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            let _ = write_synthetic_failure(&mut stdout, &session_id, &error.to_string());
            eprintln!("hsm-agent failed: {error:#}");
            ExitCode::from(1)
        }
    }
}

fn default_session_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!("headless-{nanos:x}")
}
