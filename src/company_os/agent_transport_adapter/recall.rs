//! Exact reads of indexed tool results within the admitted company, run and session.

use super::CompanyOsSpillStore;
use async_trait::async_trait;
use hsm_agent_transport::RecallStore;
use sha2::{Digest, Sha256};

/// Same maximum as the existing indexed-artifact read endpoint.
const MAX_RECALL_BYTES: usize = 16 * 1024 * 1024;

#[async_trait]
impl RecallStore for CompanyOsSpillStore {
    async fn get(&self, locator: &str) -> Result<Option<String>, String> {
        let session = self
            .recall_session_id
            .as_deref()
            .filter(|session| !session.trim().is_empty())
            .ok_or_else(|| "governed recall requires an admitted session".to_string())?;
        let mut tx = company_os_core::database::begin_read_only_tenant_transaction(
            &self.pool,
            self.company_id,
        )
        .await
        .map_err(|error| format!("begin governed recall read: {error}"))?;
        // The caller supplies only an opaque locator. Object locations come from
        // the retained index, scoped by immutable host identity, never model input.
        let row: Option<(String, String, i32, Option<String>)> = sqlx::query_as(
            r#"SELECT fil_one_bucket,fil_one_key,byte_size,metadata->>'content_digest'
                 FROM company_blob_artifacts
                WHERE company_id=$1 AND run_id=$2
                  AND artifact_type='agent_tool_result_spill'
                  AND metadata->>'session_id'=$3 AND metadata->>'locator'=$4
                  AND COALESCE(created_at > company_retention_cutoff($1,'artifacts'),TRUE)
                LIMIT 1"#,
        )
        .bind(self.company_id)
        .bind(self.run_id)
        .bind(session)
        .bind(locator)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("read governed recall index: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("commit governed recall index read: {error}"))?;
        let Some((bucket, key, size, digest)) = row else {
            return Ok(None);
        };
        let size = usize::try_from(size)
            .ok()
            .filter(|size| *size <= MAX_RECALL_BYTES)
            .ok_or_else(|| "indexed tool result exceeds the recall read limit".to_string())?;
        let digest = digest
            .filter(|digest| digest.starts_with("sha256:") && digest.len() == 71)
            .ok_or_else(|| "indexed tool result lacks integrity metadata".to_string())?;
        let bytes = crate::object_storage::get_object(&bucket, &key, size)
            .await
            .map_err(|error| format!("read governed recall object: {error}"))?;
        let actual = format!("sha256:{:x}", Sha256::digest(&bytes));
        if bytes.len() != size || actual != digest {
            return Err("recalled object failed indexed size or digest verification".to_string());
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "recalled tool output is not valid UTF-8".to_string())
    }
}
