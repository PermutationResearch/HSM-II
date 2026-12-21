//! Typed adapter for recording one admitted provider-readiness observation.
//!
//! This binary owns only the side-effect boundary: it reads the protected
//! Company OS binding and transport bearer, validates the secret-free report,
//! and posts it to the existing Company OS endpoint. Run admission and the
//! endpoint remain the authorities for whether the observation is accepted.

use anyhow::{bail, Context, Result};
use clap::Parser;
use company_os_credentials::{
    binding_paths_from_environment, env_value, private_file, resolve_binding,
};
use futures_util::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const PROVIDER_READINESS_SCHEMA: &str = "hsm.company_os.provider_readiness.v1";
const MAX_REPORT_BYTES: usize = 65_536;
const MAX_RESPONSE_BYTES: usize = 65_536;
const DEFAULT_API_BASE: &str = "http://127.0.0.1:3847";
const DEFAULT_TIMEOUT_SECONDS: f64 = 10.0;

#[derive(Debug, Parser)]
#[command(
    name = "company-os-provider-evidence",
    about = "Record one admitted provider-readiness observation"
)]
struct Cli {
    #[arg(long)]
    company_id: Uuid,
    #[arg(long)]
    run_id: Uuid,
    #[arg(long)]
    provider: String,
    #[arg(long)]
    model: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadinessReport {
    schema: String,
    harness: String,
    model: String,
    status: String,
    message: String,
    retry_at: Option<String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("company-os-provider-evidence: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    validate_identity("provider", &cli.provider)?;
    validate_identity("model", &cli.model)?;

    let report = read_report()?;
    validate_report(&report, &cli.provider, &cli.model)?;

    // Inside a governed broker the signed run grant is the only authority the
    // child holds. Present it on the grant-bound route; the server re-verifies
    // it against the live run, so no principal binding or transport bearer is
    // read here.
    if let Some((grant, signature)) = broker_run_grant()? {
        let api_base =
            env::var("HSM_COMPANY_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_owned());
        let endpoint = company_endpoint(
            &api_base,
            cli.company_id,
            &format!(
                "agent-runs/{}/capability-actions/provider-evidence",
                cli.run_id
            ),
        )?;
        let payload = json!({
            "runId": cli.run_id,
            "evidenceAsOf": chrono::Utc::now(),
            "report": report,
        });
        let timeout = configured_timeout()?;
        #[cfg(unix)]
        if let Some(file) = env::var_os("COMPANY_OS_BROKER_RUN_GRANT_FILE") {
            let socket = PathBuf::from(file).with_file_name("evidence.sock");
            if socket.try_exists()? {
                return desktop_observation(&socket, &payload, timeout);
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("build provider evidence runtime")?;
        return runtime.block_on(post_grant_bound_observation(
            endpoint, payload, &grant, &signature, timeout,
        ));
    }

    let repository_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .context("repository root must exist")?;
    let binding_paths = binding_paths_from_environment(&repository_root)?;
    let binding_path = resolve_binding(&binding_paths, Some(cli.company_id))?;
    let binding = private_file(&binding_path).with_context(|| {
        format!(
            "read protected Company OS binding {}",
            binding_path.display()
        )
    })?;
    let bound_company = env_value(&binding, "HSM_COMPANY_ID")
        .map(|value| value.trim().to_owned())
        .ok_or_else(|| anyhow::anyhow!("Company OS principal binding has no company id"))?;
    if bound_company != cli.company_id.to_string() {
        bail!("principal binding contradicts admitted company");
    }
    let principal_token = env_value(&binding, "HSM_PRINCIPAL_TOKEN")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Company OS principal binding has no usable credential"))?;
    validate_secret("principal token", &principal_token)?;

    let bearer_path = env::var_os("HSM_COMPANY_API_BEARER_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| binding_paths.auth_root.join("company-os-api.bearer"));
    let bearer_token = private_file(&bearer_path)
        .with_context(|| format!("read protected Company OS bearer {}", bearer_path.display()))?
        .trim()
        .to_owned();
    if bearer_token.is_empty() {
        bail!("Company OS bearer file is empty");
    }
    validate_secret("bearer token", &bearer_token)?;

    let endpoint = observation_endpoint(
        &env::var("HSM_COMPANY_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_owned()),
        cli.company_id,
    )?;
    let timeout = configured_timeout()?;
    let payload = json!({
        "runId": cli.run_id,
        "evidenceAsOf": chrono::Utc::now(),
        "report": report,
    });

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build provider evidence runtime")?;
    runtime.block_on(post_observation(
        endpoint,
        payload,
        &bearer_token,
        &principal_token,
        cli.company_id,
        timeout,
    ))
}

// Older servers accept observations from the admitting desktop. Its one-shot
// socket lives beside the private run file. No credentials cross this channel.
#[cfg(unix)]
fn desktop_observation(path: &Path, payload: &Value, timeout: Duration) -> Result<()> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(path).context("desktop evidence channel unavailable")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&serde_json::to_vec(payload)?)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut response = Vec::new();
    stream
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut response)?;
    if response.len() > MAX_RESPONSE_BYTES {
        bail!("desktop evidence receipt too large");
    }
    let result: Value = serde_json::from_slice(&response)?;
    if let Some(status) = result["refused"].as_u64() {
        bail!("Company OS refused desktop provider evidence with HTTP {status}");
    }
    validate_receipt(&result, payload)
}

fn validate_identity(label: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 256 || value.contains(['\r', '\n']) {
        bail!("{label} is missing or malformed");
    }
    Ok(())
}

fn validate_secret(label: &str, value: &str) -> Result<()> {
    if value.contains(['\r', '\n']) {
        bail!("Company OS {label} is malformed");
    }
    Ok(())
}

fn read_report() -> Result<ReadinessReport> {
    let mut input = String::new();
    io::stdin()
        .take((MAX_REPORT_BYTES + 1) as u64)
        .read_to_string(&mut input)
        .context("read provider readiness JSON")?;
    if input.len() > MAX_REPORT_BYTES || input.trim().is_empty() {
        bail!("provider readiness JSON is empty or too large");
    }
    serde_json::from_str(input.trim()).context("provider readiness JSON has an unsupported shape")
}

fn validate_report(report: &ReadinessReport, provider: &str, model: &str) -> Result<()> {
    if report.schema != PROVIDER_READINESS_SCHEMA
        || report.harness != provider
        || report.model != model
        || !matches!(
            report.status.as_str(),
            "ready" | "quota_exhausted" | "login_required" | "unknown"
        )
    {
        bail!("provider readiness report contradicts admitted provider/model");
    }
    if report.message.trim().is_empty() || report.message.chars().count() > 500 {
        bail!("provider readiness message must contain 1..500 characters");
    }
    Ok(())
}

fn observation_endpoint(base: &str, company_id: Uuid) -> Result<Url> {
    company_endpoint(
        base,
        company_id,
        "intelligence/resilience/provider-observations",
    )
}

/// The broker's signed run grant, when both halves are present. One half
/// without the other is a broken broker environment, not a reason to fall
/// back to a principal binding.
fn broker_run_grant() -> Result<Option<(String, String)>> {
    let read = |name: &str| {
        env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    match (
        read("COMPANY_OS_BROKER_RUN_GRANT"),
        read("COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE"),
    ) {
        (Some(grant), Some(signature)) => {
            validate_secret("run grant", &grant)?;
            validate_secret("run grant signature", &signature)?;
            Ok(Some((grant, signature)))
        }
        (None, None) => Ok(None),
        _ => bail!("broker run grant and its signature must be present together"),
    }
}

fn company_endpoint(base: &str, company_id: Uuid, suffix: &str) -> Result<Url> {
    let parsed = Url::parse(base).context("Company OS API base is not a valid URL")?;
    if parsed.scheme() != "http"
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        bail!("Company OS API base must be an exact loopback HTTP origin");
    }
    let authority = match parsed.port() {
        Some(port) => format!("{}:{port}", parsed.host_str().expect("host checked")),
        None => parsed.host_str().expect("host checked").to_owned(),
    };
    Url::parse(&format!(
        "http://{authority}/api/company/companies/{company_id}/{suffix}"
    ))
    .context("build provider evidence endpoint")
}

fn configured_timeout() -> Result<Duration> {
    let value = env::var("COMPANY_OS_PROVIDER_EVIDENCE_TIMEOUT_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(DEFAULT_TIMEOUT_SECONDS)
        .clamp(0.1, 15.0);
    if !value.is_finite() {
        bail!("provider evidence timeout is not finite");
    }
    Ok(Duration::from_secs_f64(value))
}

async fn post_observation(
    endpoint: Url,
    payload: Value,
    bearer_token: &str,
    principal_token: &str,
    company_id: Uuid,
    timeout: Duration,
) -> Result<()> {
    let request = evidence_client(timeout)?
        .post(endpoint)
        .header("Authorization", format!("Bearer {bearer_token}"))
        .header("x-hsm-principal-token", principal_token)
        .header("x-hsm-principal-company-id", company_id.to_string());
    submit_observation(request, payload).await
}

async fn post_grant_bound_observation(
    endpoint: Url,
    payload: Value,
    grant: &str,
    signature: &str,
    timeout: Duration,
) -> Result<()> {
    let request = evidence_client(timeout)?
        .post(endpoint)
        .header("x-hsm-run-capability-grant", grant)
        .header("x-hsm-run-capability-signature", signature);
    submit_observation(request, payload).await
}

fn evidence_client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .build()
        .context("build Company OS evidence client")
}

async fn submit_observation(request: reqwest::RequestBuilder, payload: Value) -> Result<()> {
    let response = request
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .context("Company OS provider evidence endpoint is unavailable")?;
    let status = response.status();
    if !status.is_success() {
        let refusal_code = read_bounded(response)
            .await
            .ok()
            .and_then(|body| safe_refusal_code(&body));
        if let Some(code) = refusal_code {
            bail!(
                "Company OS refused provider evidence with HTTP {} ({code})",
                status.as_u16()
            );
        }
        bail!(
            "Company OS refused provider evidence with HTTP {}",
            status.as_u16()
        );
    }
    let body = read_bounded(response).await?;
    let result: Value =
        serde_json::from_slice(&body).context("Company OS evidence response is invalid JSON")?;
    validate_receipt(&result, &payload)
}

fn validate_receipt(result: &Value, payload: &Value) -> Result<()> {
    if result.get("ok") != Some(&Value::Bool(true))
        || result.get("executionAuthorityCreated") != Some(&Value::Bool(false))
        || result
            .get("record")
            .and_then(Value::as_object)
            .and_then(|record| record.get("runId"))
            .and_then(Value::as_str)
            != payload.get("runId").and_then(Value::as_str)
    {
        bail!("Company OS provider evidence receipt is invalid");
    }
    Ok(())
}

fn safe_refusal_code(body: &[u8]) -> Option<&'static str> {
    let response: Value = serde_json::from_slice(body).ok()?;
    let code = match response.get("code").and_then(Value::as_str) {
        Some("delegation_required") => Some("delegation_required"),
        Some("viewer_read_only") => Some("viewer_read_only"),
        _ => None,
    };
    if code.is_some() {
        return code;
    }

    // Some Company OS admission refusals predate stable `code` fields. Map
    // only exact, static error strings; never print arbitrary response text,
    // which could contain principal or tenant details.
    match response.get("error").and_then(Value::as_str) {
        Some("principal token is bound to a different company") => {
            Some("principal_company_mismatch")
        }
        Some("principal company binding does not match the token") => {
            Some("principal_company_binding_mismatch")
        }
        Some("configured platform authority required for global mutation") => {
            Some("platform_authority_required")
        }
        Some("platform authority is valid only for global scope") => Some("invalid_platform_scope"),
        Some("company_global_safe_mode") => Some("company_safe_mode_active"),
        _ => None,
    }
}

async fn read_bounded(response: reqwest::Response) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        bail!("Company OS evidence response is too large");
    }
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("read Company OS evidence response")?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            bail!("Company OS evidence response is too large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_is_bound_to_the_provider_and_model_and_has_a_bounded_status() {
        let report = ReadinessReport {
            schema: PROVIDER_READINESS_SCHEMA.into(),
            harness: "omp".into(),
            model: "openrouter/stealth/ox-alpha".into(),
            status: "ready".into(),
            message: "ready".into(),
            retry_at: None,
        };
        assert!(validate_report(&report, "omp", "openrouter/stealth/ox-alpha").is_ok());
        assert!(validate_report(&report, "omp", "openrouter/other").is_err());
        let mut invalid = report;
        invalid.status = "accepted".into();
        assert!(validate_report(&invalid, "omp", "openrouter/stealth/ox-alpha").is_err());
    }

    #[test]
    fn endpoint_accepts_only_exact_loopback_http_origins() {
        let company_id = Uuid::new_v4();
        assert!(observation_endpoint("http://127.0.0.1:3847", company_id).is_ok());
        assert!(observation_endpoint("http://localhost/", company_id).is_ok());
        for base in [
            "https://127.0.0.1:3847",
            "http://example.test",
            "http://127.0.0.1:3847/base",
            "http://user:pass@127.0.0.1:3847",
            "http://127.0.0.1:3847?token=secret",
        ] {
            assert!(observation_endpoint(base, company_id).is_err(), "{base}");
        }
    }
}
