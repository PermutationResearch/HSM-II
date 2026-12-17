use super::{failure, HttpError};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InferenceOutput {
    pub answer: String,
    pub checkpoint_digest: String,
}

#[derive(Serialize)]
pub(super) struct InferenceInput<'a> {
    pub prompt: &'a str,
    pub conditions: &'a [String],
    pub rules: &'a serde_json::Value,
}

pub(super) async fn generate(
    base: &Path,
    base_digest: &str,
    adapter: &Path,
    checkpoint_digest: &str,
    input: &InferenceInput<'_>,
    max_tokens: u16,
) -> Result<InferenceOutput, HttpError> {
    let bytes = invoke(
        base,
        base_digest,
        adapter,
        checkpoint_digest,
        input,
        max_tokens,
    )
    .await?;
    let output: InferenceOutput = serde_json::from_slice(&bytes).map_err(|_| {
        failure(
            StatusCode::BAD_GATEWAY,
            "invalid_local_release_inference_result",
        )
    })?;
    if output.checkpoint_digest != checkpoint_digest
        || output.answer.trim().is_empty()
        || output.answer.len() > 16384
    {
        return Err(failure(
            StatusCode::BAD_GATEWAY,
            "invalid_local_release_inference_result",
        ));
    }
    Ok(output)
}

#[cfg(target_os = "macos")]
async fn invoke(
    base: &Path,
    base_digest: &str,
    adapter: &Path,
    checkpoint_digest: &str,
    input: &InferenceInput<'_>,
    max_tokens: u16,
) -> Result<Vec<u8>, HttpError> {
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    static INFERENCE_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = INFERENCE_SLOT
        .try_acquire()
        .map_err(|_| failure(StatusCode::TOO_MANY_REQUESTS, "local_release_runner_busy"))?;
    let configured_path = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "local_release_runner_unconfigured",
                )
            })
    };
    let python = configured_path("HSM_COMPANY_MODEL_RELEASE_PYTHON")?;
    let runner = configured_path("HSM_COMPANY_MODEL_RELEASE_RUNNER")?;
    let input = serde_json::to_vec(input).map_err(|_| {
        failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "serialize_local_release_input",
        )
    })?;

    // MLX v1 uses a host process with Metal access. Deny all network in the
    // kernel before Python starts, including loopback. Failure starts no fallback.
    let mut child = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1) (allow default) (deny network*)"])
        .arg(python)
        .args(["-I", "-B"])
        .arg(runner)
        .arg("infer-release")
        .arg("--base")
        .arg(base)
        .arg("--base-digest")
        .arg(base_digest)
        .arg("--adapter-dir")
        .arg(adapter)
        .arg("--checkpoint-digest")
        .arg(checkpoint_digest)
        .arg("--max-tokens")
        .arg(max_tokens.to_string())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HF_HUB_OFFLINE", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            tracing::warn!(%error, "unable to start local release runner");
            failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "local_release_runner_unavailable",
            )
        })?;
    let mut stdin = child.stdin.take().expect("runner stdin was piped");
    let mut stdout = child
        .stdout
        .take()
        .expect("runner stdout was piped")
        .take(65537);
    let exchange = async {
        stdin.write_all(&input).await?;
        drop(stdin);
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await?;
        if bytes.len() > 65536 {
            return Err(std::io::Error::other("runner output exceeded 64 KiB"));
        }
        let status = child.wait().await?;
        if !status.success() {
            return Err(std::io::Error::other(format!(
                "runner exited with {status}"
            )));
        }
        Ok(bytes)
    };
    match tokio::time::timeout(Duration::from_secs(90), exchange).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => {
            tracing::warn!(%error, "local release inference failed");
            Err(failure(
                StatusCode::BAD_GATEWAY,
                "local_release_inference_failed",
            ))
        }
        Err(_) => Err(failure(
            StatusCode::GATEWAY_TIMEOUT,
            "local_release_inference_timeout",
        )),
    }
}

#[cfg(not(target_os = "macos"))]
async fn invoke(
    _: &Path,
    _: &str,
    _: &Path,
    _: &str,
    _: &InferenceInput<'_>,
    _: u16,
) -> Result<Vec<u8>, HttpError> {
    Err(failure(
        StatusCode::NOT_IMPLEMENTED,
        "local_mlx_release_requires_macos",
    ))
}
