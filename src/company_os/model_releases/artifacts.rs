use super::{failure, HttpError};
use axum::http::StatusCode;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_RECEIPT_BYTES: u64 = 128 * 1024;
const MAX_ADAPTER_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn digest_hex(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(hex)
}

pub(super) struct StagedRelease {
    root: PathBuf,
    pub adapter: PathBuf,
}

impl StagedRelease {
    pub async fn open(company_id: Uuid, checkpoint: &str) -> Result<Self, HttpError> {
        let hex = digest_hex(checkpoint)
            .ok_or_else(|| failure(StatusCode::BAD_REQUEST, "invalid_release_checkpoint_digest"))?;
        let root = std::env::var_os("HSM_COMPANY_MODEL_RELEASE_ROOT")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "local_release_storage_unconfigured",
                )
            })?;
        let root = tokio::fs::canonicalize(root)
            .await
            .map_err(|_| unavailable())?;
        let adapter = root
            .join("tenants")
            .join(company_id.to_string())
            .join("checkpoints")
            .join(hex);
        require_directory(&adapter).await?;
        Ok(Self { root, adapter })
    }

    pub async fn base(&self, base_digest: &str) -> Result<PathBuf, HttpError> {
        let hex = digest_hex(base_digest)
            .ok_or_else(|| failure(StatusCode::CONFLICT, "invalid_release_base_digest"))?;
        let path = self.root.join("bases").join(hex);
        require_directory(&path).await?;
        Ok(path)
    }

    pub async fn receipts(&self) -> Result<(Value, Value), HttpError> {
        let adapter = self.adapter.clone();
        host_io(move || {
            let training = read_bounded(&adapter.join("training_receipt.json"), MAX_RECEIPT_BYTES)?;
            let evaluation = read_bounded(&adapter.join("evaluation.json"), MAX_RECEIPT_BYTES)?;
            Ok((
                serde_json::from_slice(&training)?,
                serde_json::from_slice(&evaluation)?,
            ))
        })
        .await
    }

    pub async fn verify_adapter(&self, config: &str, weights: &str) -> Result<(), HttpError> {
        let config = config.to_owned();
        let weights = weights.to_owned();
        let adapter = self.adapter.clone();
        let matches = host_io(move || {
            Ok(
                file_digest(&adapter.join("adapter_config.json"), MAX_RECEIPT_BYTES)? == config
                    && file_digest(&adapter.join("adapters.safetensors"), MAX_ADAPTER_BYTES)?
                        == weights,
            )
        })
        .await?;
        if matches {
            Ok(())
        } else {
            Err(failure(
                StatusCode::CONFLICT,
                "local_release_artifact_digest_mismatch",
            ))
        }
    }
}

async fn require_directory(path: &Path) -> Result<(), HttpError> {
    let canonical = tokio::fs::canonicalize(path)
        .await
        .map_err(|_| unavailable())?;
    if canonical != path
        || !tokio::fs::metadata(&canonical)
            .await
            .map_err(|_| unavailable())?
            .is_dir()
    {
        return Err(unavailable());
    }
    Ok(())
}

fn unavailable() -> HttpError {
    failure(StatusCode::CONFLICT, "local_release_artifact_unavailable")
}

async fn host_io<T: Send + 'static>(
    run: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, HttpError> {
    match tokio::task::spawn_blocking(run).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not verify staged local model artifact");
            Err(unavailable())
        }
        Err(error) => {
            tracing::warn!(%error, "staged local model verification task failed");
            Err(unavailable())
        }
    }
}

fn bounded_file(path: &Path, limit: u64) -> io::Result<io::Take<File>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a bounded regular release file",
        ));
    }
    Ok(File::open(path)?.take(limit + 1))
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let size = bounded_file(path, limit)?.read_to_end(&mut bytes)?;
    if size as u64 > limit || size == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid release file size",
        ));
    }
    Ok(bytes)
}

fn file_digest(path: &Path, limit: u64) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let size = io::copy(&mut bounded_file(path, limit)?, &mut hasher)?;
    if size == 0 || size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid release artifact size",
        ));
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}
