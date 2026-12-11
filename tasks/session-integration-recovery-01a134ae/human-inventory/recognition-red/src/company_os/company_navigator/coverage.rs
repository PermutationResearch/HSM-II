//! Coverage and freshness map: what Company OS knows about this company,
//! which connector or source last synchronized successfully, what cannot be
//! performed right now, and exactly why. A projection over existing tables;
//! it records nothing.

use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::context::{StoreStatus, DOMAINS};
use super::lifecycle;
use super::ApiError;

pub(crate) const COVERAGE_SCHEMA: &str = "hsm.company_os.navigator_coverage.v1";

const FRESH_CONNECTOR_SECONDS: f64 = 24.0 * 3600.0;
const FRESH_SOURCE_SECONDS: f64 = 7.0 * 24.0 * 3600.0;

/// Canonical stores the map counts. Table and column names are compile-time
/// literals; nothing from the request reaches the SQL text.
const COUNTED_STORES: &[(&str, &str, &str)] = &[
    ("client", "company_customers", "updated_at"),
    ("request", "customer_requests", "updated_at"),
    ("task", "tasks", "created_at"),
    ("message", "company_email_operator_queue", "updated_at"),
    ("order", "company_orders", "updated_at"),
    ("ticket", "company_tickets", "updated_at"),
    ("invoice", "company_invoices", "updated_at"),
];

fn db(context: &str, error: sqlx::Error) -> ApiError {
    crate::company_os::db_err(context, error)
}

fn freshness(
    has_success: bool,
    failing: bool,
    age_seconds: Option<f64>,
    fresh_window: f64,
) -> &'static str {
    if failing {
        "failing"
    } else if !has_success {
        "never"
    } else if age_seconds.is_some_and(|age| age > fresh_window) {
        "stale"
    } else {
        "fresh"
    }
}

async fn domain_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, ApiError> {
    let mut rows = Vec::new();
    for domain in DOMAINS {
        let mut entry = json!({
            "domain": domain.domain,
            "store": domain.store,
            "status": domain.status.as_str(),
            "reason": domain.reason,
        });
        if let Some((_, table, column)) = COUNTED_STORES
            .iter()
            .find(|(name, _, _)| *name == domain.domain)
        {
            let sql = format!(
                "SELECT count(*)::bigint AS row_count, max({column})::text AS freshest_at \
                 FROM {table} WHERE company_id=$1"
            );
            let row = sqlx::query(&sql)
                .bind(company_id)
                .fetch_one(pool)
                .await
                .map_err(|error| db("navigator coverage domain count", error))?;
            entry["row_count"] = json!(row.get::<i64, _>("row_count"));
            entry["freshest_at"] = json!(row.get::<Option<String>, _>("freshest_at"));
        }
        rows.push(entry);
    }
    Ok(rows)
}

async fn connector_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, ApiError> {
    let rows = sqlx::query(
        r#"SELECT id, connector_key, label, provider_key, status,
                  last_success_at::text AS last_success_at,
                  last_failure_at::text AS last_failure_at,
                  last_error,
                  date_part('epoch', now() - last_success_at)::float8 AS success_age_seconds,
                  (last_failure_at IS NOT NULL
                     AND (last_success_at IS NULL OR last_failure_at > last_success_at)) AS failed_after_success
           FROM company_connectors
           WHERE company_id=$1
           ORDER BY connector_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db("navigator coverage connectors", error))?;
    Ok(rows
        .iter()
        .map(|row| {
            let status: String = row.get("status");
            let last_success: Option<String> = row.get("last_success_at");
            let failed_after_success: bool = row.get("failed_after_success");
            let failing = failed_after_success || status == "error";
            let age: Option<f64> = row.get("success_age_seconds");
            json!({
                "id": row.get::<Uuid, _>("id"),
                "connector_key": row.get::<String, _>("connector_key"),
                "label": row.get::<String, _>("label"),
                "provider_key": row.get::<String, _>("provider_key"),
                "status": status,
                "last_success_at": last_success,
                "last_failure_at": row.get::<Option<String>, _>("last_failure_at"),
                "last_error": row.get::<Option<String>, _>("last_error"),
                "freshness": freshness(last_success.is_some(), failing, age, FRESH_CONNECTOR_SECONDS),
                "failed_after_success": failed_after_success,
            })
        })
        .collect())
}

async fn source_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, ApiError> {
    let rows = sqlx::query(
        r#"SELECT s.id, s.source_kind, s.name, s.status, s.sync_mode,
                  s.last_sync_at::text AS last_sync_at,
                  date_part('epoch', now() - s.last_sync_at)::float8 AS sync_age_seconds,
                  r.status AS run_status, r.finished_at::text AS run_finished_at, r.error AS run_error
           FROM company_business_sources s
           LEFT JOIN LATERAL (
               SELECT status, finished_at, error
               FROM company_data_sync_runs
               WHERE source_id = s.id
               ORDER BY created_at DESC LIMIT 1
           ) r ON TRUE
           WHERE s.company_id=$1
           ORDER BY s.source_kind, s.name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db("navigator coverage business sources", error))?;
    Ok(rows
        .iter()
        .map(|row| {
            let status: String = row.get("status");
            let run_status: Option<String> = row.get("run_status");
            let last_sync: Option<String> = row.get("last_sync_at");
            let failing = status == "error" || run_status.as_deref() == Some("failed");
            let age: Option<f64> = row.get("sync_age_seconds");
            let mut fresh = freshness(last_sync.is_some(), failing, age, FRESH_SOURCE_SECONDS);
            if fresh == "fresh" && (status == "degraded" || status == "paused") {
                fresh = "stale";
            }
            json!({
                "id": row.get::<Uuid, _>("id"),
                "source_kind": row.get::<String, _>("source_kind"),
                "name": row.get::<String, _>("name"),
                "status": status,
                "sync_mode": row.get::<String, _>("sync_mode"),
                "last_sync_at": last_sync,
                "last_run": {
                    "status": run_status,
                    "finished_at": row.get::<Option<String>, _>("run_finished_at"),
                    "error": row.get::<Option<String>, _>("run_error"),
                },
                "freshness": fresh,
            })
        })
        .collect())
}

async fn mail_summary(pool: &PgPool, company_id: Uuid) -> Result<Value, ApiError> {
    let row = sqlx::query(
        r#"SELECT count(*)::bigint AS items,
                  (count(*) FILTER (WHERE status LIKE 'pending%'))::bigint AS pending,
                  count(DISTINCT mailbox)::bigint AS mailboxes,
                  max(created_at)::text AS latest_at,
                  (min(created_at) FILTER (WHERE status LIKE 'pending%'))::text AS oldest_pending_at
           FROM company_email_operator_queue WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|error| db("navigator coverage mail", error))?;
    Ok(json!({
        "store": "company_email_operator_queue",
        "items": row.get::<i64, _>("items"),
        "pending": row.get::<i64, _>("pending"),
        "mailboxes": row.get::<i64, _>("mailboxes"),
        "latest_at": row.get::<Option<String>, _>("latest_at"),
        "oldest_pending_at": row.get::<Option<String>, _>("oldest_pending_at"),
    }))
}

/// Open capability gaps, deduplicated by fingerprint, most frequent first.
pub(crate) async fn gap_rows(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<Value>, ApiError> {
    let rows = sqlx::query(
        r#"SELECT g.subject_id AS fingerprint,
                  count(*)::bigint AS frequency,
                  min(g.created_at)::text AS first_seen,
                  max(g.created_at)::text AS last_seen,
                  (array_agg(g.id ORDER BY g.created_at, g.id))[1] AS first_receipt_id,
                  (array_agg(g.payload ORDER BY g.created_at DESC, g.id DESC))[1] AS latest_payload,
                  (array_agg(g.payload ->> 'business_impact' ORDER BY g.created_at DESC, g.id DESC)
                     FILTER (WHERE g.payload ->> 'business_impact' IS NOT NULL))[1] AS business_impact,
                  (array_agg(g.payload ->> 'dri' ORDER BY g.created_at DESC, g.id DESC)
                     FILTER (WHERE g.payload ->> 'dri' IS NOT NULL))[1] AS dri
           FROM governance_events g
           WHERE g.company_id=$1 AND g.action=$2 AND g.subject_type=$3
             AND NOT EXISTS (
               SELECT 1 FROM governance_events d
               WHERE d.company_id=$1 AND d.action='outcome_radar_decision'
                 AND d.subject_type='outcome_radar'
                 AND d.subject_id = 'gap:' || (
                   SELECT f.id::text FROM governance_events f
                   WHERE f.company_id=$1 AND f.action=$2 AND f.subject_type=$3
                     AND f.subject_id=g.subject_id
                   ORDER BY f.created_at, f.id LIMIT 1)
             )
           GROUP BY g.subject_id
           ORDER BY frequency DESC, last_seen DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(lifecycle::RECEIPT_GAP)
    .bind(lifecycle::SUBJECT_GAP)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|error| db("navigator coverage gaps", error))?;
    Ok(rows
        .iter()
        .map(|row| {
            let first_receipt: Uuid = row.get("first_receipt_id");
            let payload: sqlx::types::Json<Value> = row.get("latest_payload");
            json!({
                "fingerprint": row.get::<String, _>("fingerprint"),
                "frequency": row.get::<i64, _>("frequency"),
                "first_seen": row.get::<String, _>("first_seen"),
                "last_seen": row.get::<String, _>("last_seen"),
                "radar_id": format!("gap:{first_receipt}"),
                "requested_capability_id": payload.0["requested_capability_id"],
                "missing": payload.0["missing"],
                "intent": payload.0["intent"],
                "business_impact": row.get::<Option<String>, _>("business_impact"),
                "dri": row.get::<Option<String>, _>("dri"),
                "suggested_capabilities": payload.0["suggested_capabilities"],
            })
        })
        .collect())
}

/// True count of distinct open capability gaps, independent of the `LIMIT`
/// applied by `gap_rows` for its top-N listing.
async fn gap_count(pool: &PgPool, company_id: Uuid) -> Result<i64, ApiError> {
    let row = sqlx::query(
        r#"SELECT count(*)::bigint AS open_count FROM (
             SELECT g.subject_id
             FROM governance_events g
             WHERE g.company_id=$1 AND g.action=$2 AND g.subject_type=$3
               AND NOT EXISTS (
                 SELECT 1 FROM governance_events d
                 WHERE d.company_id=$1 AND d.action='outcome_radar_decision'
                   AND d.subject_type='outcome_radar'
                   AND d.subject_id = 'gap:' || (
                     SELECT f.id::text FROM governance_events f
                     WHERE f.company_id=$1 AND f.action=$2 AND f.subject_type=$3
                       AND f.subject_id=g.subject_id
                     ORDER BY f.created_at, f.id LIMIT 1)
               )
             GROUP BY g.subject_id
           ) open_gaps"#,
    )
    .bind(company_id)
    .bind(lifecycle::RECEIPT_GAP)
    .bind(lifecycle::SUBJECT_GAP)
    .fetch_one(pool)
    .await
    .map_err(|error| db("navigator coverage gap count", error))?;
    Ok(row.get::<i64, _>("open_count"))
}

pub(crate) async fn coverage_map(pool: &PgPool, company_id: Uuid) -> Result<Value, ApiError> {
    let safe_mode = super::safe_mode_enabled(pool, company_id).await?;
    let domains = domain_rows(pool, company_id).await?;
    let connectors = connector_rows(pool, company_id).await?;
    let sources = source_rows(pool, company_id).await?;
    let mail = mail_summary(pool, company_id).await?;
    let gaps = gap_rows(pool, company_id, 10).await?;
    let open_gap_count = gap_count(pool, company_id).await?;

    let mut cannot_perform = Vec::new();
    if safe_mode {
        cannot_perform.push(json!({
            "what": "any capability that lowers to a task or mutates company state",
            "why": "global safe mode is enabled; mutation admission fails closed",
            "remedy": "an owner/admin disables safe mode via capability-home/safe-mode",
        }));
    }
    for connector in connectors
        .iter()
        .filter(|c| matches!(c["freshness"].as_str(), Some("failing") | Some("never")))
    {
        let last_error = connector["last_error"].as_str().unwrap_or("no error recorded");
        let why = match connector["freshness"].as_str() {
            Some("never") => "the connector has never synchronized successfully".to_string(),
            _ if connector["last_success_at"].is_null() => format!(
                "the connector has never synchronized successfully; last error: {last_error}"
            ),
            _ if connector["failed_after_success"].as_bool().unwrap_or(false) => {
                format!("last failure is newer than the last success: {last_error}")
            }
            _ => format!("the connector is reporting an error: {last_error}"),
        };
        cannot_perform.push(json!({
            "what": format!("work depending on connector `{}`", connector["connector_key"].as_str().unwrap_or("?")),
            "why": why,
            "remedy": "repair the connector; Outcome Radar carries this as a proposal",
        }));
    }
    for source in sources.iter().filter(|s| {
        matches!(
            s["freshness"].as_str(),
            Some("failing") | Some("never") | Some("stale")
        )
    }) {
        cannot_perform.push(json!({
            "what": format!("fresh {} decisions from source `{}`", source["source_kind"].as_str().unwrap_or("?"), source["name"].as_str().unwrap_or("?")),
            "why": format!("source freshness is {}", source["freshness"].as_str().unwrap_or("unknown")),
            "remedy": "run or repair the sync; decisions until then rest on stale evidence",
        }));
    }
    if sources.is_empty() {
        cannot_perform.push(json!({
            "what": "CRM / sales freshness checks",
            "why": "no business source is configured for this company",
            "remedy": "register a business source so sync receipts land in company_data_sync_runs",
        }));
    }
    let unavailable = DOMAINS
        .iter()
        .filter(|d| d.status == StoreStatus::Unavailable)
        .map(|d| d.domain)
        .collect::<Vec<_>>();
    cannot_perform.push(json!({
        "what": format!("resolve {} entities from a canonical store", unavailable.join(", ")),
        "why": "Company OS has no table for these domains",
        "remedy": "bind them by reference (`<domain>:<selector>`); the navigator lowers the work into governed tasks and keeps the reference on the task",
    }));

    Ok(json!({
        "schema": COVERAGE_SCHEMA,
        "company_id": company_id,
        "safe_mode": {"enabled": safe_mode},
        "domains": domains,
        "connectors": connectors,
        "business_sources": sources,
        "mail": mail,
        "capability_gaps": {
            "open": open_gap_count,
            "top": gaps,
        },
        "cannot_perform": cannot_perform,
        "summary": {
            "connectors_failing": connectors.iter().filter(|c| c["freshness"] == "failing").count(),
            "connectors_stale": connectors.iter().filter(|c| c["freshness"] == "stale").count(),
            "sources_stale_or_failing": sources.iter().filter(|s| matches!(s["freshness"].as_str(), Some("stale") | Some("failing") | Some("never"))).count(),
            "domains_unavailable": unavailable.len(),
        },
        "generated_at": chrono::Utc::now().to_rfc3339(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_classifies_never_failing_stale_fresh() {
        assert_eq!(freshness(false, false, None, 10.0), "never");
        assert_eq!(freshness(true, true, Some(1.0), 10.0), "failing");
        assert_eq!(freshness(true, false, Some(11.0), 10.0), "stale");
        assert_eq!(freshness(true, false, Some(9.0), 10.0), "fresh");
        assert_eq!(freshness(false, true, None, 10.0), "failing");
    }
}
