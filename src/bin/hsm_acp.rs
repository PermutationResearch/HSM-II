//! hsm_acp — Persistent ACP stdio adapter for editor hosts.
//!
//! Production entrypoint for the Agent Client Protocol. The `HSM_ACP_VERIFIED_*`
//! values are an authenticated-host handoff contract: this process must be
//! launched by the Company OS host after it has verified the principal token.
//! The adapter itself only receives the resulting identity and scopes; it never
//! accepts a bearer token or treats client JSON as authority.
//!
//! Unlike the pure protocol library, this binary owns Company OS ledger
//! authority: when a verified handoff is present it constructs the canonical
//! PostgreSQL refusal recorder so every governance refusal at the ACP boundary
//! becomes a durable receipt. A verified handoff without a reachable ledger is
//! a startup failure, not a silently unrecorded session.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{bail, Context};
use clap::Parser;
use hsm_agent_cli::{
    host_handoff, run_acp_stdio, AcpRefusalRecorder, AcpServerConfig, HeadlessConfig,
    ProviderProtocol,
};
use hyper_stigmergy::company_os::acp_refusal_recorder::PostgresAcpRefusalRecorder;

#[derive(Debug, Parser)]
#[command(name = "hsm_acp", about = "HSM Agent Client Protocol stdio adapter")]
struct Args {
    #[arg(long)]
    provider_base_url: String,
    #[arg(long, value_enum, default_value_t = ProviderProtocol::OpenAiCompatible)]
    provider_protocol: ProviderProtocol,
    /// Optional consistency assertion. The authenticated host's
    /// `HSM_ACP_VERIFIED_HOST_MODEL_BINDING` is the only model authority.
    #[arg(long)]
    model: Option<String>,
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

/// Build the durable Company OS refusal recorder for a verified handoff.
///
/// The adapter never migrates the shared ledger: it connects with migrations
/// disabled and refuses to start if the configured schema is behind. Absent
/// authority (a standalone launch with no `HSM_ACP_VERIFIED_*` handoff) runs
/// without a recorder, where every governed scope is denied anyway.
async fn refusal_recorder(
    authorization: &hsm_agent_cli::acp::AcpAuthorization,
) -> anyhow::Result<Option<Arc<dyn AcpRefusalRecorder>>> {
    if authorization.principal().is_empty() {
        eprintln!(
            "hsm_acp: no authenticated host handoff; running deny-all without a Company OS refusal recorder"
        );
        return Ok(None);
    }
    let pool = company_os_core::database::connect_optional_with_migrations(false)
        .await
        .context("Company OS ledger connection failed for the ACP refusal recorder")?;
    let Some(pool) = pool else {
        bail!(
            "an authenticated ACP handoff requires the Company OS ledger; set HSM_COMPANY_OS_DATABASE_URL (and the role-separated lane URLs) so refusal receipts are durable"
        );
    };
    Ok(Some(Arc::new(PostgresAcpRefusalRecorder::new(pool))))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let authorization = host_handoff::host_authorization()?;
    let host_attested_model = std::env::var("HSM_ACP_VERIFIED_MODEL").ok();
    let host_model_binding = host_handoff::parse_host_model_binding(
        std::env::var("HSM_ACP_VERIFIED_HOST_MODEL_BINDING")
            .ok()
            .as_deref(),
    )?
    .ok_or_else(|| {
        anyhow::anyhow!(
            "HSM_ACP_VERIFIED_HOST_MODEL_BINDING is required; raw --model or environment model names are not authority"
        )
    })?;
    let model_affinity = host_handoff::resolve_bound_model_affinity(
        args.model.as_deref(),
        host_attested_model.as_deref(),
        &host_model_binding,
    )?;
    let api_key = match args.api_key_env {
        Some(name) => Some(
            std::env::var(&name)
                .with_context(|| format!("API key environment variable {name:?} is unset"))?,
        ),
        None => None,
    };
    let refusal_recorder = refusal_recorder(&authorization).await?;
    let config = AcpServerConfig {
        runtime: HeadlessConfig {
            provider_protocol: args.provider_protocol,
            provider_base_url: args.provider_base_url,
            api_key,
            model: model_affinity.model,
            request_timeout: Duration::from_secs(args.timeout_seconds.max(1)),
            max_attempts: args.max_attempts,
            system_prompt: args.system_prompt,
            journal_path: args.journal_path,
            host_model_binding: Some(host_model_binding),
        },
        authorization,
        agent_name: "hsm-agent".to_owned(),
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
        // The stdio adapter cannot create workspace-checkpoint authority from
        // a local path. A Company OS embedding may inject its own admitted
        // AcpResumeAuthority through the library API.
        resume_authority: None,
        refusal_recorder,
    };
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    run_acp_stdio(config, reader, writer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_adapter_rejects_local_resume_store_authority() {
        let parsed = Args::try_parse_from([
            "hsm_acp",
            "--provider-base-url",
            "http://127.0.0.1:8080/v1",
            "--resume-store-path",
            "/tmp/acp-owned-checkpoints.json",
        ]);
        assert!(
            parsed.is_err(),
            "workspace checkpoints must be supplied by a Company OS host, not owned by ACP"
        );
    }
}
