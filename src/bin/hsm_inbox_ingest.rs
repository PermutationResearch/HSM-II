//! Convert unread IMAP messages into Company OS gateway tasks.
//!
//! The gateway accepts the message and creates/reuses the task before this
//! process marks the IMAP message read. A failed Company OS request therefore
//! remains retryable, while gateway idempotency makes a process restart safe.
//!
//! Required environment:
//! - `HSM_API_BASE`
//! - `HSM_COMPANY_ID`
//! - `HSM_COMPANY_OS_PRINCIPAL_TOKEN` (or `HSM_COMPANY_PRINCIPAL_TOKEN`)
//! - `HSM_IMAP_SERVER`, `HSM_IMAP_USER`, `HSM_IMAP_PASSWORD`
//!
//! Optional environment:
//! - `HSM_COMPANY_API_BEARER_TOKEN` / `HSM_COMPANY_API_TOKEN`
//! - `HSM_EMAIL_INGEST_OWNER_PERSONA` (worker owner for newly created tasks)
//! - `HSM_EMAIL_CONNECTOR_KEY` (Company OS email connector to manage)
//! - `HSM_EMAIL_GATEWAY_WORKSPACE` (stable external workspace override)
//! - `HSM_EMAIL_INGEST_POLL_INTERVAL` (seconds, default `30`)

use anyhow::{anyhow, bail, Context, Result};
use clap::Parser;
use hyper_stigmergy::email::email_config_from_env;
use hyper_stigmergy::EmailClient;
use reqwest::Client;
use serde::Serialize;
use serde_json::json;
use std::time::Duration;
use tracing::{error, info, warn};

const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";
const PRINCIPAL_COMPANY_HEADER: &str = "x-hsm-principal-company-id";
const MAX_ERROR_BYTES: usize = 1024;

#[derive(Parser, Debug)]
#[command(name = "hsm-inbox-ingest")]
struct Cli {
    /// Maximum unread messages to submit per poll.
    #[arg(short, long, default_value_t = 10)]
    limit: usize,

    #[arg(short, long, default_value = "INBOX")]
    mailbox: String,

    /// Poll once and exit instead of running continuously.
    #[arg(long)]
    once: bool,

    /// Override the worker persona placed on newly created tasks.
    #[arg(long)]
    owner_persona: Option<String>,

    /// Company OS email connector key. Company OS verifies it is connected
    /// and resolves the configured worker when this is supplied.
    #[arg(long)]
    connector_key: Option<String>,

    /// Override the stable external workspace identity used for idempotency.
    #[arg(long)]
    gateway_workspace: Option<String>,

    /// Poll interval in seconds for continuous mode. When not passed, falls
    /// back to `HSM_EMAIL_INGEST_POLL_INTERVAL`, then 30. Plain `u64` with a
    /// `default_value_t` could not tell "not passed" apart from an explicit
    /// `--poll-interval 30`, so an explicit 30 was always silently overridden
    /// by the env var.
    #[arg(long)]
    poll_interval: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GatewayInbound {
    platform: &'static str,
    external_workspace_id: String,
    external_thread_id: String,
    external_message_id: String,
    sender_ref: String,
    text: String,
    connector_key: Option<String>,
    owner_persona: Option<String>,
    subject: Option<String>,
    metadata: serde_json::Value,
    artifact_refs: Vec<String>,
}

struct Config {
    api_base: String,
    company_id: String,
    principal_token: String,
    api_bearer: Option<String>,
}

impl Config {
    fn from_env() -> Result<Self> {
        let api_base = std::env::var("HSM_API_BASE")
            .context("HSM_API_BASE is required (e.g. http://127.0.0.1:3847)")?;
        let company_id = std::env::var("HSM_COMPANY_ID").context("HSM_COMPANY_ID is required")?;
        let principal_token = std::env::var("HSM_COMPANY_OS_PRINCIPAL_TOKEN")
            .or_else(|_| std::env::var("HSM_COMPANY_PRINCIPAL_TOKEN"))
            .context("HSM_COMPANY_OS_PRINCIPAL_TOKEN is required")?;
        let api_bearer = std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
            .ok()
            .or_else(|| std::env::var("HSM_COMPANY_API_TOKEN").ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        Ok(Self {
            api_base: api_base.trim_end_matches('/').to_string(),
            company_id,
            principal_token,
            api_bearer,
        })
    }
}

async fn submit_message(
    http: &Client,
    config: &Config,
    email_client: &EmailClient,
    item: &hyper_stigmergy::ImapFetchedMessage,
    mailbox: &str,
    workspace: &str,
    owner_persona: Option<&str>,
    connector_key: Option<&str>,
) -> Result<()> {
    let email = &item.email;
    let text = format!(
        "From: {}\nTo: {}\nSubject: {}\n\n{}",
        email.from,
        email.to.join(", "),
        email.subject,
        email.body
    );
    let inbound = GatewayInbound {
        platform: "email",
        external_workspace_id: workspace.to_string(),
        external_thread_id: if email.thread_id.trim().is_empty() {
            email.id.clone()
        } else {
            email.thread_id.clone()
        },
        external_message_id: email.id.clone(),
        sender_ref: email.from.clone(),
        text,
        connector_key: connector_key
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string),
        owner_persona: owner_persona
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string),
        subject: Some(email.subject.clone()).filter(|value| !value.trim().is_empty()),
        metadata: json!({
            "source": "imap",
            "mailbox": mailbox,
            "email_id": email.id,
            "to": email.to,
            "timestamp": email.timestamp,
            "labels": email.labels,
            "attachment_count": email.attachments.len(),
        }),
        artifact_refs: Vec::new(),
    };

    let url = format!(
        "{}/api/company/companies/{}/gateway/inbound",
        config.api_base, config.company_id
    );
    let mut request = http
        .post(url)
        .header(PRINCIPAL_TOKEN_HEADER, &config.principal_token)
        .header(PRINCIPAL_COMPANY_HEADER, &config.company_id)
        .json(&inbound);
    if let Some(token) = &config.api_bearer {
        request = request.bearer_auth(token);
    }
    let mut response = request.send().await.context("submit email to gateway")?;
    if !response.status().is_success() {
        let status = response.status();
        // Cap actual bytes read from the wire at MAX_ERROR_BYTES, rather than
        // reading the whole body via `.text()` and truncating afterward by
        // `.chars().take(..)` (a Unicode scalar count, not a byte count, so a
        // multi-byte-heavy body could still cost several times the name's
        // budget before truncation ever applied).
        let mut body_bytes: Vec<u8> = Vec::new();
        while body_bytes.len() < MAX_ERROR_BYTES {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    let remaining = MAX_ERROR_BYTES - body_bytes.len();
                    if chunk.len() > remaining {
                        body_bytes.extend_from_slice(&chunk[..remaining]);
                        break;
                    }
                    body_bytes.extend_from_slice(&chunk);
                }
                _ => break,
            }
        }
        let body = String::from_utf8_lossy(&body_bytes).into_owned();
        bail!("gateway rejected email {}: {} ({body})", email.id, status);
    }

    // Read acknowledgement is intentionally last. If this fails, the next
    // poll retries the same idempotent gateway request and then retries read.
    email_client
        .mark_read_in_mailbox(mailbox, &email.id)
        .await
        .with_context(|| format!("mark IMAP message {} read in mailbox {mailbox:?}", email.id))?;
    info!(message_id = %email.id, subject = %email.subject, "email accepted as Company OS task");
    Ok(())
}

async fn poll_once(
    http: &Client,
    config: &Config,
    email_client: &EmailClient,
    cli: &Cli,
    workspace: &str,
    owner_persona: Option<&str>,
    connector_key: Option<&str>,
) -> Result<usize> {
    let messages = email_client
        .fetch_unseen_mailbox_with_raw(&cli.mailbox, cli.limit)
        .await
        .with_context(|| format!("fetch unread IMAP messages from {:?}", cli.mailbox))?;
    let mut failures = 0usize;
    for item in &messages {
        if let Err(error) = submit_message(
            http,
            config,
            email_client,
            item,
            &cli.mailbox,
            workspace,
            owner_persona,
            connector_key,
        )
        .await
        {
            failures += 1;
            error!(message_id = %item.email.id, %error, "email was not accepted; leaving it unread");
        }
    }
    if failures > 0 {
        bail!(
            "{failures} of {} email(s) were not accepted",
            messages.len()
        );
    }
    Ok(messages.len())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();
    let config = Config::from_env()?;
    let poll_interval = cli.poll_interval.unwrap_or_else(|| {
        std::env::var("HSM_EMAIL_INGEST_POLL_INTERVAL")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(30)
    });
    let owner_persona = cli
        .owner_persona
        .clone()
        .or_else(|| std::env::var("HSM_EMAIL_INGEST_OWNER_PERSONA").ok());
    let connector_key = cli
        .connector_key
        .clone()
        .or_else(|| std::env::var("HSM_EMAIL_CONNECTOR_KEY").ok());
    let email_config = email_config_from_env()?.ok_or_else(|| {
        anyhow!("set HSM_IMAP_SERVER, HSM_IMAP_USER, and HSM_IMAP_PASSWORD for email ingest")
    })?;
    let email_client = EmailClient::connect(&email_config).await?;
    let workspace = cli
        .gateway_workspace
        .clone()
        .or_else(|| std::env::var("HSM_EMAIL_GATEWAY_WORKSPACE").ok())
        .unwrap_or_else(|| format!("email:{}:{}", email_config.imap.username, cli.mailbox));
    let http = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;

    loop {
        let poll_result = poll_once(
            &http,
            &config,
            &email_client,
            &cli,
            &workspace,
            owner_persona.as_deref(),
            connector_key.as_deref(),
        )
        .await;
        match poll_result {
            Ok(count) => info!(count, "email ingest poll complete"),
            Err(error) if cli.once => return Err(error),
            Err(error) => warn!(%error, "email ingest poll failed"),
        }
        if cli.once {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(poll_interval.max(1))) => {}
            _ = tokio::signal::ctrl_c() => {
                info!("email ingest shutting down");
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::GatewayInbound;
    use serde_json::json;

    #[test]
    fn serializes_owner_persona_as_gateway_contract_field() {
        let body = GatewayInbound {
            platform: "email",
            external_workspace_id: "email:inbox".to_string(),
            external_thread_id: "thread-1".to_string(),
            external_message_id: "message-1".to_string(),
            sender_ref: "sender@example.com".to_string(),
            text: "Subject: request\n\nPlease help".to_string(),
            connector_key: Some("outlook-mail".to_string()),
            owner_persona: Some("openclaw".to_string()),
            subject: Some("request".to_string()),
            metadata: json!({"source":"imap"}),
            artifact_refs: Vec::new(),
        };
        let value = serde_json::to_value(body).expect("gateway JSON");
        assert_eq!(value["platform"], "email");
        assert_eq!(value["connectorKey"], "outlook-mail");
        assert_eq!(value["ownerPersona"], "openclaw");
        assert_eq!(value["artifactRefs"], json!([]));
    }
}
