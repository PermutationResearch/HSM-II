use std::{path::PathBuf, time::Duration};

use anyhow::{anyhow, bail, Context};
use clap::Parser;
use hsm_agent_cli::{
    acp::{AcpAuthorization, AcpScope},
    run_acp_stdio, AcpServerConfig, HeadlessConfig, ProviderProtocol,
};

/// Persistent ACP stdio adapter for editor hosts.
///
/// The HSM_ACP_VERIFIED_* values are an authenticated-host handoff contract:
/// this process must be launched by the Company OS host after it has verified
/// the principal token. The adapter itself only receives the resulting
/// identity and scopes; it never accepts a bearer token or treats client JSON
/// as authority.
#[derive(Debug, Parser)]
#[command(name = "hsm_acp", about = "HSM Agent Client Protocol stdio adapter")]
struct Args {
    #[arg(long)]
    provider_base_url: String,
    #[arg(long, value_enum, default_value_t = ProviderProtocol::OpenAiCompatible)]
    provider_protocol: ProviderProtocol,
    #[arg(long)]
    model: String,
    /// Environment variable containing the provider bearer token.
    #[arg(long)]
    api_key_env: Option<String>,
    /// Append-only durable provider evidence journal.
    #[arg(long)]
    journal_path: Option<PathBuf>,
    #[arg(long)]
    system_prompt: Option<String>,
    #[arg(long, default_value_t = 120)]
    timeout_seconds: u64,
    #[arg(long, default_value_t = 3)]
    max_attempts: u32,
}

fn host_authorization() -> anyhow::Result<AcpAuthorization> {
    const REQUIRED: [&str; 3] = [
        "HSM_ACP_VERIFIED_COMPANY_ID",
        "HSM_ACP_VERIFIED_PRINCIPAL",
        "HSM_ACP_VERIFIED_SCOPES",
    ];
    let missing = REQUIRED
        .iter()
        .filter(|name| std::env::var(name).map_or(true, |value| value.trim().is_empty()))
        .copied()
        .collect::<Vec<_>>();
    if missing.len() == REQUIRED.len() {
        return Ok(AcpAuthorization::deny_all());
    }
    if !missing.is_empty() {
        bail!(
            "Company OS received an incomplete authorization handoff; the authenticated host must provide all of {} together (missing {})",
            REQUIRED.join(", "),
            missing.join(", "),
        );
    }
    let company_id = std::env::var("HSM_ACP_VERIFIED_COMPANY_ID")?;
    let principal = std::env::var("HSM_ACP_VERIFIED_PRINCIPAL")?;
    let raw_scopes = std::env::var("HSM_ACP_VERIFIED_SCOPES")?;
    let mut scopes = Vec::new();
    for scope in raw_scopes
        .split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
    {
        scopes.push(match scope {
            "company_os:tasks" => AcpScope::Tasks,
            "company_os:tools" => AcpScope::Tools,
            "company_os:workspace_files" => AcpScope::WorkspaceFiles,
            other => return Err(anyhow!("unsupported ACP scope {other:?}")),
        });
    }
    AcpAuthorization::verified(company_id, principal, scopes).map_err(anyhow::Error::msg)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let authorization = host_authorization()?;
    let api_key = match args.api_key_env {
        Some(name) => Some(
            std::env::var(&name)
                .with_context(|| format!("API key environment variable {name:?} is unset"))?,
        ),
        None => None,
    };
    let config = AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: args.provider_protocol,
            provider_base_url: args.provider_base_url,
            api_key,
            model: args.model,
            request_timeout: Duration::from_secs(args.timeout_seconds.max(1)),
            max_attempts: args.max_attempts,
            system_prompt: args.system_prompt,
            journal_path: args.journal_path,
        },
        authorization,
        agent_name: "hsm-agent".to_owned(),
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    run_acp_stdio(config, reader, writer).await
}
