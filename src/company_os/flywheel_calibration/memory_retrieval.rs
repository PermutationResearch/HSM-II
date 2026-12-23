use axum::{http::HeaderMap, Json};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use super::{db_err, ApiError};

const VERIFIED_USES: &str = concat!(
    r#"WITH calibration_window AS (
    SELECT $4::timestamptz AS as_of, $4::timestamptz - make_interval(days => $2::int) AS since
), "#,
    include_str!("verified_memory_uses.sql"),
    r#", distinct_uses AS (
    SELECT DISTINCT ON (terminal_receipt_id, memory_id, memory_version)
           id, created_at,
           jsonb_build_object(
               'episode_id', payload->'episode_id',
               'task_id', payload->'task_id',
               'inference_receipt_id', payload->'inference_receipt_id',
               'recommendation_sequence', payload->'recommendation_sequence',
               'observation_id', payload->'observation_id',
               'terminal_receipt_id', terminal_receipt_id,
               'terminal_generation', payload->'terminal_generation',
               'terminal_receipt_hash', payload->'terminal_receipt_hash',
               'run_id', payload->'run_id',
               'memory_id', payload->'memory_id',
               'version', payload->'version',
               'content_digest', payload->'content_digest'
           ) AS point
      FROM verified_memory_uses
     ORDER BY terminal_receipt_id, memory_id, memory_version, created_at, id
)
SELECT point, count(*) OVER () AS verified_uses
  FROM distinct_uses
 ORDER BY created_at DESC, id DESC
 LIMIT $3"#,
);

pub(super) async fn report(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    window_days: i64,
    limit: i64,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin memory retrieval calibration report", error))?;
    super::super::http_ops::require_company_human_owner_admin_read_tx(
        &mut tx,
        company_id,
        headers,
        "memory retrieval calibration report",
    )
    .await?;
    let generated_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("read memory retrieval calibration ledger clock", error))?;
    let rows: Vec<(SqlxJson<Value>, i64)> = sqlx::query_as(VERIFIED_USES)
        .bind(company_id)
        .bind(window_days as i32)
        .bind(limit)
        .bind(generated_at)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db_err("load verified memory retrieval uses", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("close memory retrieval calibration report", error))?;
    let verified_uses = rows.first().map_or(0, |(_, count)| *count);
    let points = rows
        .into_iter()
        .map(|(point, _)| point.0)
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "schema": "hsm.flywheel.calibration.memory-retrieval.v1",
        "companyId": company_id,
        "choiceClass": "memory_retrieval",
        "generatedAt": generated_at,
        "windowDays": window_days,
        "recordLimit": limit,
        "summary": {
            "verifiedUses": verified_uses,
            "returnedPoints": points.len(),
            "truncated": verified_uses > limit
        },
        "points": points,
        "notes": ["Each use is a distinct memory version tied to a currently valid terminal receipt. The count describes verified uses within the reporting window."]
    })))
}
