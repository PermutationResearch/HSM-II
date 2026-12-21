//! Append-only receipts of what the context compiler handed a run.
//!
//! `GET /api/company/tasks/:task_id/llm-context` assembles the system-prompt
//! addon a worker sees. The manifest of that assembly (sections, bytes,
//! digests, and now omissions with reasons) used to be logged and returned
//! inline only. This ledger makes it durable and joinable to the run, so a
//! later reader can answer "what did this run actually see, and what did it
//! not see, and why" from the database alone.
//!
//! One row per assembly. The row is a receipt, never a cache: two calls for the
//! same task produce two rows, and the `rendered_digest` says whether they saw
//! the same text.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::context_manifest::ContextManifest;

pub const CONTEXT_MANIFEST_SCHEMA: &str = "hsm.company_os.context_manifest.v1";
pub const COMPANY_LLM_CONTEXT_SCOPE: &str = "company_llm_context";

/// Everything the ledger needs for one receipt.
pub struct ManifestReceipt<'a> {
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub scope: &'a str,
    pub manifest: &'a ContextManifest,
    /// Digest of the exact rendered text, from
    /// [`crate::context_manifest::rendered_digest`].
    pub rendered_digest: &'a str,
}

/// Record one manifest. Runs in its own tenant-bound transaction so the
/// receipt commits independently of the caller's response path.
pub async fn record(pool: &PgPool, receipt: ManifestReceipt<'_>) -> Result<Uuid, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, receipt.company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let manifest_json = serde_json::to_value(receipt.manifest)
        .map_err(|error| sqlx::Error::Protocol(format!("context manifest encode: {error}")))?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_context_manifests
             (company_id, task_id, run_id, scope, schema,
              total_raw_bytes, total_emitted_bytes,
              sections_included, sections_omitted, sections_truncated,
              rendered_digest, manifest)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           RETURNING id"#,
    )
    .bind(receipt.company_id)
    .bind(receipt.task_id)
    .bind(receipt.run_id)
    .bind(receipt.scope)
    .bind(CONTEXT_MANIFEST_SCHEMA)
    .bind(receipt.manifest.total_raw_bytes as i64)
    .bind(receipt.manifest.total_emitted_bytes as i64)
    .bind(receipt.manifest.included_count() as i32)
    .bind(receipt.manifest.omitted_count() as i32)
    .bind(receipt.manifest.truncated_count() as i32)
    .bind(receipt.rendered_digest)
    .bind(sqlx::types::Json(json!({
        "schema": CONTEXT_MANIFEST_SCHEMA,
        "sections": manifest_json["sections"],
        "total_raw_bytes": receipt.manifest.total_raw_bytes,
        "total_emitted_bytes": receipt.manifest.total_emitted_bytes,
    })))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_manifest::{
        company_task_llm_context_manifest_with_sections, rendered_digest, ContextSectionInput,
        ContextTier,
    };

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Manifest ledger') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_manifest_is_recorded_with_its_omissions_and_digest(pool: PgPool) {
        let company_id = company(&pool, "manifest-ledger-record").await;
        let manifest = company_task_llm_context_manifest_with_sections(
            vec![
                ContextSectionInput::new("task", "do the thing"),
                ContextSectionInput::omitted("vision_alignment", "disabled:HSM_VISION"),
            ],
            |_| ContextTier::Hot,
        );
        let digest = rendered_digest("do the thing");
        let id = record(
            &pool,
            ManifestReceipt {
                company_id,
                task_id: None,
                run_id: None,
                scope: COMPANY_LLM_CONTEXT_SCOPE,
                manifest: &manifest,
                rendered_digest: &digest,
            },
        )
        .await
        .expect("record manifest");

        let row: (i32, i32, String, sqlx::types::Json<serde_json::Value>) = sqlx::query_as(
            "SELECT sections_included, sections_omitted, rendered_digest, manifest \
             FROM company_context_manifests WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("read manifest");
        assert_eq!(row.0, 1);
        assert_eq!(row.1, 1);
        assert_eq!(row.2, digest);
        assert_eq!(
            row.3 .0["sections"][1]["omission_reason"],
            "disabled:HSM_VISION"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn manifests_are_append_only(pool: PgPool) {
        let company_id = company(&pool, "manifest-ledger-append-only").await;
        let manifest = company_task_llm_context_manifest_with_sections(
            vec![ContextSectionInput::new("task", "x")],
            |_| ContextTier::Hot,
        );
        let digest = rendered_digest("x");
        let id = record(
            &pool,
            ManifestReceipt {
                company_id,
                task_id: None,
                run_id: None,
                scope: COMPANY_LLM_CONTEXT_SCOPE,
                manifest: &manifest,
                rendered_digest: &digest,
            },
        )
        .await
        .expect("record manifest");
        let error = sqlx::query("UPDATE company_context_manifests SET scope='x' WHERE id=$1")
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("update must be refused");
        assert!(error.to_string().contains("append-only"), "{error}");
        let error = sqlx::query("DELETE FROM company_context_manifests WHERE id=$1")
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("delete must be refused");
        assert!(error.to_string().contains("append-only"), "{error}");
    }
}
