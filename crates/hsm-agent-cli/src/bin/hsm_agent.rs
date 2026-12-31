use std::{
    fs,
    io::{self, BufRead},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use clap::{error::ErrorKind, Parser, ValueEnum};
use hsm_agent_cli::{
    run_replay_streaming_json_with_overrides_and_timeout, run_streaming_json_with_prefix,
    validate_host_model_binding, write_synthetic_failure, HeadlessConfig, ProviderProtocol,
};

const HOST_MODEL_BINDING_ENV: &str = "HSM_AGENT_VERIFIED_HOST_MODEL_BINDING";

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputFormat {
    StreamingJson,
}

#[derive(Debug, Parser)]
#[command(name = "hsm-agent", about = "Headless HSM agent runtime adapter")]
struct Args {
    /// One-shot prompt. When omitted, the first newline-delimited stdin frame
    /// is accepted before any async runtime, provider, journal, or replay
    /// initialization occurs.
    #[arg(long)]
    prompt: Option<String>,
    #[arg(long)]
    provider_base_url: Option<String>,
    /// Provider wire protocol. Local HTTP uses the OpenAI-compatible wire
    /// format without credentials; custom codecs are available to embedders.
    #[arg(long, value_enum, default_value_t = ProviderProtocol::OpenAiCompatible)]
    provider_protocol: ProviderProtocol,
    #[arg(long)]
    model: Option<String>,
    /// Environment variable containing the bearer token. Tokens are never
    /// accepted as command-line values.
    #[arg(long)]
    api_key_env: Option<String>,
    #[arg(long)]
    session_id: Option<String>,
    /// Append-only durable provider evidence journal for this session.
    #[arg(long)]
    journal_path: Option<PathBuf>,
    /// Read an AgentEvent JSONL recording and run keyless replay instead of a provider.
    #[arg(long, conflicts_with_all = ["provider_base_url", "model", "api_key_env", "journal_path"])]
    replay_jsonl: Option<PathBuf>,
    /// Optional versioned JSON sidecar selecting deterministic replay faults.
    #[arg(long, requires = "replay_jsonl")]
    replay_overrides: Option<PathBuf>,
    #[arg(long)]
    system_prompt: Option<String>,
    /// Explicit reviewed UTF-8 excerpt (1 to 8192 bytes), sent as quoted user data.
    #[arg(long, conflicts_with = "replay_jsonl")]
    project_reference: Option<PathBuf>,
    /// Enable project routing on endpoints that accept prompt_cache_key.
    #[arg(long, requires = "project_reference")]
    project_cache_key: bool,
    #[arg(long, default_value_t = 120)]
    timeout_seconds: u64,
    #[arg(long, default_value_t = 3)]
    max_attempts: u32,
    #[arg(long, value_enum, default_value_t = OutputFormat::StreamingJson)]
    output_format: OutputFormat,
}

fn main() -> ExitCode {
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

    // This is the cold-start seam. The process accepts the first request from
    // argv or stdin before constructing Tokio, opening files, reading replay
    // recordings, resolving credentials, or validating provider-only config.
    // Keep this synchronous and deliberately boring: it is the only work the
    // minimal CLI must do before it has useful input.
    let prompt = match args.prompt.as_deref() {
        Some(prompt) => prompt.to_owned(),
        None => {
            report_pre_input_ready();
            match read_stdin_prompt() {
                Ok(prompt) => prompt,
                Err(error) => {
                    eprintln!("hsm-agent: {error}");
                    return ExitCode::from(2);
                }
            }
        }
    };
    report_input_accepted();
    if std::env::var_os("HSM_AGENT_STARTUP_ONLY").is_some() {
        return ExitCode::SUCCESS;
    }
    let session_id = args.session_id.clone().unwrap_or_else(default_session_id);
    let mut stdout = io::stdout().lock();

    // Configuration errors are still usage errors, but they are intentionally
    // checked only after the first prompt has been accepted. This preserves
    // the CLI's exit-code contract without moving provider-only validation back
    // into the cold-start path.
    if let Err(message) = validate_after_input(&args) {
        let _ = write_synthetic_failure(&mut stdout, &session_id, &message);
        eprintln!("hsm-agent: {message}");
        return ExitCode::from(2);
    }

    // Measurement-only barrier at the last synchronous seam before Tokio,
    // credentials, journal files, replay files, TLS, or provider clients can
    // be initialized. The marker is emitted only when explicitly requested;
    // ordinary invocations perform no extra I/O or environment lookup here.
    if std::env::var_os("HSM_AGENT_PRE_PROVIDER_PROBE").is_some() {
        report_pre_provider_ready();
        if let Err(error) = wait_for_probe_release() {
            eprintln!("hsm-agent: pre-provider probe release failed: {error}");
            return ExitCode::from(2);
        }
        return ExitCode::SUCCESS;
    }

    // Build the async runtime only after input acceptance. This keeps Tokio's
    // timers, reactor, task slabs, and scheduler out of the pre-input path.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = write_synthetic_failure(&mut stdout, &session_id, &error.to_string());
            eprintln!("hsm-agent: could not initialize runtime: {error}");
            return ExitCode::from(1);
        }
    };
    let result = runtime.block_on(run_after_input(
        args,
        prompt,
        session_id.clone(),
        &mut stdout,
    ));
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

fn read_stdin_prompt() -> anyhow::Result<String> {
    let stdin = io::stdin();
    let mut stdin = stdin.lock();
    let mut prompt = String::new();
    let bytes = stdin.read_line(&mut prompt)?;
    if bytes == 0 {
        anyhow::bail!("stdin ended before a prompt was accepted");
    }
    normalize_prompt_line(&mut prompt)
}

fn validate_after_input(args: &Args) -> Result<(), String> {
    if args.replay_jsonl.is_none() && (args.provider_base_url.is_none() || args.model.is_none()) {
        return Err(
            "--provider-base-url and --model are required unless --replay-jsonl is used".to_owned(),
        );
    }
    // The pre-provider probe intentionally stops before provider execution and
    // remains usable by the cold-start measurement harness.  Every real
    // provider-backed turn must carry the authenticated, immutable binding.
    if args.replay_jsonl.is_none()
        && std::env::var(HOST_MODEL_BINDING_ENV)
            .or_else(|_| std::env::var("HSM_ACP_VERIFIED_HOST_MODEL_BINDING"))
            .map_or(true, |value| value.trim().is_empty())
        && std::env::var_os("HSM_AGENT_PRE_PROVIDER_PROBE").is_none()
    {
        return Err(format!(
            "{HOST_MODEL_BINDING_ENV} is required; a raw --model is not model authority"
        ));
    }
    Ok(())
}

fn load_host_model_binding(expected_model: &str) -> anyhow::Result<serde_json::Value> {
    let raw = std::env::var(HOST_MODEL_BINDING_ENV)
        .or_else(|_| std::env::var("HSM_ACP_VERIFIED_HOST_MODEL_BINDING"))
        .map_err(|_| anyhow::anyhow!("{HOST_MODEL_BINDING_ENV} is unset"))?;
    let binding: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| anyhow::anyhow!("{HOST_MODEL_BINDING_ENV} is invalid JSON: {error}"))?;
    validate_host_model_binding(Some(&binding), Some(expected_model))?;
    Ok(binding)
}

fn normalize_prompt_line(prompt: &mut String) -> anyhow::Result<String> {
    while matches!(prompt.as_bytes().last(), Some(b'\n' | b'\r')) {
        prompt.pop();
    }
    if prompt.is_empty() {
        anyhow::bail!("stdin prompt must not be empty");
    }
    Ok(std::mem::take(prompt))
}

fn report_input_accepted() {
    if std::env::var_os("HSM_AGENT_STARTUP_TRACE").is_some() {
        eprintln!("hsm-agent: input-accepted-at={}", startup_timestamp());
    }
}

fn report_pre_input_ready() {
    if std::env::var_os("HSM_AGENT_STARTUP_TRACE").is_some() {
        eprintln!(
            "hsm-agent: pre-input-ready-at={} pid={}",
            startup_timestamp(),
            std::process::id()
        );
    }
}

fn report_pre_provider_ready() {
    if std::env::var_os("HSM_AGENT_STARTUP_TRACE").is_some() {
        eprintln!(
            "hsm-agent: pre-provider-ready-at={} pid={}",
            startup_timestamp(),
            std::process::id()
        );
    }
}

fn wait_for_probe_release() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdin = stdin.lock();
    let mut release = String::new();
    stdin.read_line(&mut release).map(|_| ())
}

fn startup_timestamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |_| "0.000000000".to_owned(),
            |now| format!("{}.{:09}", now.as_secs(), now.subsec_nanos()),
        )
}

async fn run_after_input(
    args: Args,
    prompt: String,
    session_id: String,
    stdout: &mut impl io::Write,
) -> anyhow::Result<bool> {
    if let Some(path) = args.replay_jsonl {
        let recording = fs::read_to_string(&path)
            .map_err(|error| anyhow::anyhow!("read replay JSONL {}: {error}", path.display()))?;
        let overrides = args
            .replay_overrides
            .as_ref()
            .map(|path| {
                fs::read_to_string(path).map_err(|error| {
                    anyhow::anyhow!("read replay override sidecar {}: {error}", path.display())
                })
            })
            .transpose()?;
        return run_replay_streaming_json_with_overrides_and_timeout(
            &recording,
            overrides.as_deref(),
            prompt,
            stdout,
            Some(Duration::from_secs(args.timeout_seconds.max(1))),
        )
        .await;
    }

    let provider_base_url = args.provider_base_url.ok_or_else(|| {
        anyhow::anyhow!("--provider-base-url is required unless --replay-jsonl is used")
    })?;
    let model = args
        .model
        .ok_or_else(|| anyhow::anyhow!("--model is required unless --replay-jsonl is used"))?;
    let host_model_binding = load_host_model_binding(&model)?;
    let api_key = match &args.api_key_env {
        Some(name) => Some(
            std::env::var(&name)
                .map_err(|_| anyhow::anyhow!("API key environment variable {name:?} is unset"))?,
        ),
        None => None,
    };
    let prefix = if let Some(path) = args.project_reference {
        use hsm_agent_provider_http::ProjectPrefix;
        use std::io::Read;
        if std::env::var("AGENT_PROJECT_MODE").as_deref() == Ok("isolated") {
            anyhow::bail!("project references are disabled in isolated jobs");
        }
        if !fs::symlink_metadata(&path)?.is_file() {
            anyhow::bail!("project reference must be a regular file");
        }
        let mut excerpt = String::new();
        fs::File::open(path)?
            .take(ProjectPrefix::MAX_BYTES as u64 + 1)
            .read_to_string(&mut excerpt)?;
        let mut reference = ProjectPrefix::new(&excerpt).map_err(anyhow::Error::msg)?;
        if args.project_cache_key {
            let account = serde_json::to_string(&(
                &host_model_binding["provider"],
                &host_model_binding["attestation"],
                &args.api_key_env,
            ))?;
            reference = reference.with_routing(
                std::env::current_dir()?.as_os_str().as_encoded_bytes(),
                &account,
            );
        }
        Some(reference)
    } else {
        None
    };
    run_streaming_json_with_prefix(
        HeadlessConfig {
            provider_protocol: args.provider_protocol,
            provider_base_url,
            api_key,
            model,
            request_timeout: Duration::from_secs(args.timeout_seconds.max(1)),
            max_attempts: args.max_attempts,
            system_prompt: args.system_prompt,
            journal_path: args.journal_path,
            host_model_binding: Some(host_model_binding),
        },
        prompt,
        session_id,
        stdout,
        prefix,
    )
    .await
}

fn default_session_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!("headless-{nanos:x}")
}

#[cfg(test)]
mod tests {
    use super::normalize_prompt_line;

    #[test]
    fn prompt_contract_is_one_non_empty_line() {
        let mut prompt = "hello\r\n".to_owned();
        assert_eq!(normalize_prompt_line(&mut prompt).unwrap(), "hello");
        let mut empty = "\n".to_owned();
        assert!(normalize_prompt_line(&mut empty).is_err());
    }
}
