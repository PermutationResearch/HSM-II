//! S3-compatible object storage (Fil One and AWS-style endpoints).
//!
//! Env: `HSM_OBJECT_STORE=s3`, `HSM_S3_*` — see `.env.example`.

use std::env;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub key_prefix: String,
    pub force_path_style: bool,
}

#[derive(Debug, Serialize)]
pub struct BlobPutResult {
    pub key: String,
    pub bucket: String,
    pub bytes: usize,
}

pub fn s3_enabled() -> bool {
    cfg!(feature = "s3-object-storage")
        && env::var("HSM_OBJECT_STORE")
            .map(|v| v.trim().eq_ignore_ascii_case("s3"))
            .unwrap_or(false)
}

pub fn load_s3_config() -> Result<S3Config, String> {
    if !s3_enabled() {
        return Err("HSM_OBJECT_STORE is not s3".into());
    }
    let bucket = env::var("HSM_S3_BUCKET")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if bucket.is_empty() {
        return Err("HSM_S3_BUCKET is not set (create a bucket in Fil One dashboard)".into());
    }
    Ok(S3Config {
        endpoint: env::var("HSM_S3_ENDPOINT")
            .unwrap_or_else(|_| "https://eu-west-1.s3.fil.one".into())
            .trim()
            .trim_end_matches('/')
            .to_string(),
        region: env::var("HSM_S3_REGION").unwrap_or_else(|_| "eu-west-1".into()),
        bucket,
        access_key: env::var("HSM_S3_ACCESS_KEY_ID")
            .map_err(|_| "HSM_S3_ACCESS_KEY_ID missing".to_string())?,
        secret_key: env::var("HSM_S3_SECRET_ACCESS_KEY")
            .map_err(|_| "HSM_S3_SECRET_ACCESS_KEY missing".to_string())?,
        key_prefix: env::var("HSM_S3_KEY_PREFIX").unwrap_or_else(|_| "dev".into()),
        force_path_style: env::var("HSM_S3_FORCE_PATH_STYLE")
            .map(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
            .unwrap_or(true),
    })
}

fn object_key(cfg: &S3Config, company_id: Uuid, task_id: Uuid, label: &str) -> String {
    let prefix = cfg.key_prefix.trim().trim_matches('/');
    let safe_label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{prefix}/company/{company_id}/tasks/{task_id}/{safe_label}/{}.json",
        Uuid::new_v4()
    )
}

fn company_level_key(
    cfg: &S3Config,
    company_id: Uuid,
    artifact_type: &str,
    host_id: Option<&str>,
    run_label: Option<&str>,
) -> String {
    let prefix = cfg.key_prefix.trim().trim_matches('/');
    let safe_type: String = artifact_type
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let host = host_id.unwrap_or("unknown-host");
    let safe_host: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let run = run_label.unwrap_or("run");
    let safe_run: String = run
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let date = chrono::Utc::now().format("%Y%m%d");
    format!(
        "{prefix}/company/{company_id}/{safe_type}/{date}/{safe_host}/{safe_run}/{}.json",
        Uuid::new_v4()
    )
}

#[cfg(feature = "s3-object-storage")]
async fn put_bytes_at_key(key: &str, body: &[u8]) -> Result<BlobPutResult, String> {
    let cfg = load_s3_config()?;
    let region = s3::Region::Custom {
        region: cfg.region.clone(),
        endpoint: cfg.endpoint.clone(),
    };
    let credentials = s3::creds::Credentials::new(
        Some(&cfg.access_key),
        Some(&cfg.secret_key),
        None,
        None,
        None,
    )
    .map_err(|e| format!("s3 credentials: {e}"))?;

    let mut bucket =
        s3::Bucket::new(&cfg.bucket, region, credentials).map_err(|e| format!("s3 bucket: {e}"))?;
    if cfg.force_path_style {
        bucket = bucket.with_path_style();
    }

    bucket
        .put_object(key, body)
        .await
        .map_err(|e| format!("s3 put_object: {e}"))?;

    Ok(BlobPutResult {
        key: key.to_string(),
        bucket: cfg.bucket.clone(),
        bytes: body.len(),
    })
}

#[cfg(not(feature = "s3-object-storage"))]
async fn put_bytes_at_key(_key: &str, _body: &[u8]) -> Result<BlobPutResult, String> {
    Err("S3 object storage support is not compiled; enable s3-object-storage".to_string())
}

/// Delete one object. Idempotent: a missing key (404) counts as success, so a
/// retry after a partial failure converges instead of wedging.
///
/// Takes the bucket from the caller (the blob index stores it per row) rather
/// than from config, so rows written under an older bucket stay deletable
/// after a bucket rename in the environment.
#[cfg(feature = "s3-object-storage")]
pub async fn delete_object(bucket_name: &str, key: &str) -> Result<(), String> {
    let cfg = load_s3_config()?;
    let region = s3::Region::Custom {
        region: cfg.region.clone(),
        endpoint: cfg.endpoint.clone(),
    };
    let credentials = s3::creds::Credentials::new(
        Some(&cfg.access_key),
        Some(&cfg.secret_key),
        None,
        None,
        None,
    )
    .map_err(|e| format!("s3 credentials: {e}"))?;
    let mut bucket =
        s3::Bucket::new(bucket_name, region, credentials).map_err(|e| format!("s3 bucket: {e}"))?;
    if cfg.force_path_style {
        bucket = bucket.with_path_style();
    }
    let response = bucket
        .delete_object(key)
        .await
        .map_err(|e| format!("s3 delete_object: {e}"))?;
    let code = response.status_code();
    if (200..300).contains(&code) || code == 404 {
        Ok(())
    } else {
        Err(format!("s3 delete_object status {code}"))
    }
}

#[cfg(not(feature = "s3-object-storage"))]
pub async fn delete_object(_bucket_name: &str, _key: &str) -> Result<(), String> {
    Err("S3 object storage support is not compiled; enable s3-object-storage".to_string())
}

/// Task-scoped JSON blob (agent-chat turns, per-task traces).
pub async fn put_json_blob(
    company_id: Uuid,
    task_id: Uuid,
    label: &str,
    body: &[u8],
) -> Result<BlobPutResult, String> {
    let cfg = load_s3_config()?;
    let key = object_key(&cfg, company_id, task_id, label);
    put_bytes_at_key(&key, body).await
}

/// Company-scoped blob (nightly harness bundles, cross-machine regression, trace batch exports).
pub async fn put_company_blob(
    company_id: Uuid,
    artifact_type: &str,
    host_id: Option<&str>,
    run_label: Option<&str>,
    body: &[u8],
) -> Result<BlobPutResult, String> {
    let cfg = load_s3_config()?;
    let key = company_level_key(&cfg, company_id, artifact_type, host_id, run_label);
    put_bytes_at_key(&key, body).await
}

#[derive(Debug, Deserialize)]
pub struct BlobStoreRequest {
    pub company_id: uuid::Uuid,
    #[serde(default)]
    pub task_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub run_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub trace_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub label: Option<String>,
    pub body: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub artifact_type: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub run_label: Option<String>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}
