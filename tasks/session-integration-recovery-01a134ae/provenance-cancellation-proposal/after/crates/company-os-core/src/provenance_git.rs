//! Bounded Git reads owned by their awaiting provenance check.

use std::io;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_OUTPUT_BYTES: u64 = 32 * 1024 * 1024;

async fn read_output(reader: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_OUTPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_OUTPUT_BYTES {
        return Err(io::Error::other("publication Git output exceeds limit"));
    }
    Ok(bytes)
}

pub(crate) async fn output(root: &Path, args: &[&str]) -> anyhow::Result<Output> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Dropping a canceled public startup future must also kill its direct
        // Git child. Normal/error/timeout paths additionally await completion.
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Git stdout missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Git stderr missing"))?;
    let result = tokio::time::timeout(COMMAND_TIMEOUT, async {
        tokio::try_join!(child.wait(), read_output(stdout), read_output(stderr))
    })
    .await;
    match result {
        Ok(Ok((status, stdout, stderr))) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        failure => {
            let original = match failure {
                Ok(Err(error)) => anyhow::Error::from(error),
                Err(_) => anyhow::Error::from(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "publication Git command timed out",
                )),
                Ok(Ok(_)) => unreachable!(),
            };
            // Preserve the original refusal if child cleanup also fails.
            match tokio::time::timeout(CLEANUP_TIMEOUT, child.kill()).await {
                Ok(Ok(())) => Err(original),
                Ok(Err(error)) => {
                    Err(original.context(format!("publication Git cleanup failed: {error}")))
                }
                Err(_) => Err(original.context("publication Git cleanup timed out")),
            }
        }
    }
}
