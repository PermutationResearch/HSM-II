//! Durable storage for AI-news digest runs.
//!
//! One row per on-demand digest run, tenant-scoped, receipt-linked. The
//! `digest` JSONB body is the redacted structured proposal
//! (`sections[].stories[]{headline,handle,summary,url}`); `status='fallback'`
//! marks the deterministic mechanical digest stored when the model output
//! failed the strict contract.

use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction, types::Json as SqlxJson};
use uuid::Uuid;

pub const STATUS_COMPLETED: &str = "completed";
pub const STATUS_FALLBACK: &str = "fallback";

const MAX_LIST_LIMIT: i64 = 100;

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct NewsDigestRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub status: String,
    pub source_url: String,
    pub feed_title: Option<String>,
    pub fetched_item_count: i32,
    pub title: String,
    pub lead_markdown: String,
    pub digest: Value,
    pub model_id: Option<String>,
    pub generation_receipt: Option<Value>,
    pub receipt_id: Option<Uuid>,
    pub created_at: String,
}

/// List-view projection: everything except the JSONB bodies.
#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct NewsDigestSummaryRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub status: String,
    pub source_url: String,
    pub feed_title: Option<String>,
    pub fetched_item_count: i32,
    pub title: String,
    pub model_id: Option<String>,
    pub created_at: String,
}

pub struct NewDigest<'a> {
    pub company_id: Uuid,
    pub status: &'a str,
    pub source_url: &'a str,
    pub feed_title: Option<&'a str>,
    pub fetched_item_count: i32,
    pub title: &'a str,
    pub lead_markdown: &'a str,
    pub digest: &'a Value,
    pub model_id: Option<&'a str>,
    pub generation_receipt: Option<&'a Value>,
    pub receipt_id: Uuid,
}

/// Inserts one digest row in the caller's governed transaction and returns
/// the stored row. The caller mints the `news_digest_created` receipt in the
/// same transaction; `receipt_id` links the row to it.
///
/// # Errors
///
/// Database errors only — the caller has already validated the payload.
pub(crate) async fn insert_digest_tx(
    tx: &mut Transaction<'_, Postgres>,
    digest: NewDigest<'_>,
) -> Result<NewsDigestRow, sqlx::Error> {
    sqlx::query_as::<_, NewsDigestRow>(
        r#"INSERT INTO company_news_digests
               (company_id, status, source_url, feed_title, fetched_item_count,
                title, lead_markdown, digest, model_id, generation_receipt, receipt_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           RETURNING id, company_id, status, source_url, feed_title, fetched_item_count,
                     title, lead_markdown, digest, model_id, generation_receipt,
                     receipt_id, created_at::text"#,
    )
    .bind(digest.company_id)
    .bind(digest.status)
    .bind(digest.source_url)
    .bind(digest.feed_title)
    .bind(digest.fetched_item_count)
    .bind(digest.title)
    .bind(digest.lead_markdown)
    .bind(SqlxJson(digest.digest))
    .bind(digest.model_id)
    .bind(digest.generation_receipt.map(SqlxJson))
    .bind(digest.receipt_id)
    .fetch_one(&mut **tx)
    .await
}

/// # Errors
///
/// Database errors only.
pub async fn list_digests(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<NewsDigestSummaryRow>, sqlx::Error> {
    sqlx::query_as::<_, NewsDigestSummaryRow>(
        r#"SELECT id, company_id, status, source_url, feed_title, fetched_item_count,
                  title, model_id, created_at::text
             FROM company_news_digests
            WHERE company_id = $1
            ORDER BY created_at DESC
            LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit.clamp(1, MAX_LIST_LIMIT))
    .fetch_all(pool)
    .await
}

/// # Errors
///
/// Database errors only — absence is `Ok(None)`.
pub async fn get_digest(
    pool: &PgPool,
    company_id: Uuid,
    digest_id: Uuid,
) -> Result<Option<NewsDigestRow>, sqlx::Error> {
    sqlx::query_as::<_, NewsDigestRow>(
        r#"SELECT id, company_id, status, source_url, feed_title, fetched_item_count,
                  title, lead_markdown, digest, model_id, generation_receipt,
                  receipt_id, created_at::text
             FROM company_news_digests
            WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(digest_id)
    .fetch_one(pool)
    .await
    .map(Some)
    .or_else(|error| match error {
        sqlx::Error::RowNotFound => Ok(None),
        other => Err(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn seed_company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Digest Co', '/tmp/digest', '{}')
               RETURNING id"#,
        )
        .bind(format!("digest-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_list_get_are_tenant_scoped(pool: PgPool) {
        let company_a = seed_company(&pool).await;
        let company_b = seed_company(&pool).await;
        let body = json!({"sections":[{"heading":"Latest items","stories":[
            {"headline":"h","handle":"h","summary":"s","url":"https://alignednews.com/stories/one"}
        ]}]});
        let mut tx = pool.begin().await.unwrap();
        let row = insert_digest_tx(
            &mut tx,
            NewDigest {
                company_id: company_a,
                status: STATUS_COMPLETED,
                source_url: "https://alignednews.com/feed.xml",
                feed_title: Some("Aligned News"),
                fetched_item_count: 1,
                title: "AI news digest",
                lead_markdown: "lead",
                digest: &body,
                model_id: Some("test-model"),
                generation_receipt: Some(&json!({"latency_ms": 12})),
                receipt_id: Uuid::new_v4(),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(row.company_id, company_a);
        assert_eq!(row.status, STATUS_COMPLETED);
        assert_eq!(row.digest, body);

        let listed = list_digests(&pool, company_a, 10).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, row.id);

        assert!(list_digests(&pool, company_b, 10).await.unwrap().is_empty());
        assert!(
            get_digest(&pool, company_b, row.id)
                .await
                .unwrap()
                .is_none()
        );
        let fetched = get_digest(&pool, company_a, row.id).await.unwrap().unwrap();
        assert_eq!(fetched.lead_markdown, "lead");
    }
}
