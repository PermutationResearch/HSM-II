//! Active human-review effort and approval queue latency are distinct evidence.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementMethod {
    ExplicitTimer,
    OperatorEntered,
    ImportedDuration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewConfidence {
    Verified,
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEffortReceipt {
    pub id: Uuid,
    pub active_started_at: Option<DateTime<Utc>>,
    pub active_ended_at: Option<DateTime<Utc>>,
    pub active_seconds: u64,
    pub measurement_method: MeasurementMethod,
    pub confidence: ReviewConfidence,
    pub supersedes_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalQueueEvent {
    pub approval_request_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueLatencySummary {
    /// `None` means no completed queue interval was observed.
    pub total_seconds: Option<u64>,
    pub completed_count: u64,
    pub pending_count: u64,
    pub invalid_count: u64,
    pub complete: bool,
    pub approval_request_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReviewSummary {
    /// `None` means active effort was not observed. It must not be read as zero.
    pub active_seconds: Option<u64>,
    pub active_receipt_ids: Vec<Uuid>,
    pub confidence: ReviewConfidence,
    pub queue: QueueLatencySummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReviewQuery {
    pub company_id: Uuid,
    pub workflow_id: Uuid,
    pub workflow_version: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
}

#[derive(Debug)]
pub enum HumanReviewQueryError {
    InvalidWindow,
    Database(sqlx::Error),
    InvalidStoredValue { field: &'static str, value: String },
}

impl std::fmt::Display for HumanReviewQueryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidWindow => formatter.write_str("invalid human-review query window"),
            Self::Database(error) => error.fmt(formatter),
            Self::InvalidStoredValue { field, value } => {
                write!(formatter, "invalid stored {field}: {value}")
            }
        }
    }
}

impl std::error::Error for HumanReviewQueryError {}

impl From<sqlx::Error> for HumanReviewQueryError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Debug, FromRow)]
struct ReceiptRow {
    id: Uuid,
    active_started_at: Option<DateTime<Utc>>,
    active_ended_at: Option<DateTime<Utc>>,
    active_seconds: i64,
    measurement_method: String,
    confidence: String,
    supersedes_id: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct ApprovalRow {
    approval_request_id: Uuid,
    created_at: DateTime<Utc>,
    decided_at: Option<DateTime<Utc>>,
}

pub async fn load_human_review_summary(
    pool: &PgPool,
    query: &HumanReviewQuery,
) -> Result<HumanReviewSummary, HumanReviewQueryError> {
    if query.company_id.is_nil()
        || query.workflow_id.is_nil()
        || query.workflow_version.trim().is_empty()
        || query.starts_at >= query.ends_at
        || query.ends_at > query.as_of
    {
        return Err(HumanReviewQueryError::InvalidWindow);
    }
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, query.company_id).await?;
    let rows = sqlx::query_as::<_, ReceiptRow>(
        r#"SELECT id,active_started_at,active_ended_at,active_seconds,
                  measurement_method,confidence,supersedes_id
             FROM company_workflow_review_effort_receipts
            WHERE company_id=$1 AND workflow_id=$2 AND workflow_version=$3
              AND recorded_at<=$6 AND retention_until>clock_timestamp()
              AND (
                  (active_started_at IS NULL AND recorded_at>=$4 AND recorded_at<$5)
                  OR
                  (active_started_at<$5 AND active_ended_at>$4)
              )
            ORDER BY recorded_at,id"#,
    )
    .bind(query.company_id)
    .bind(query.workflow_id)
    .bind(&query.workflow_version)
    .bind(query.starts_at)
    .bind(query.ends_at)
    .bind(query.as_of)
    .fetch_all(&mut *tx)
    .await?;
    let mut receipts = Vec::with_capacity(rows.len());
    for row in rows {
        receipts.push(HumanEffortReceipt {
            id: row.id,
            active_started_at: row.active_started_at,
            active_ended_at: row.active_ended_at,
            active_seconds: row.active_seconds.max(0) as u64,
            measurement_method: parse_method(&row.measurement_method)?,
            confidence: parse_confidence(&row.confidence)?,
            supersedes_id: row.supersedes_id,
        });
    }
    let approval_rows = sqlx::query_as::<_, ApprovalRow>(
        r#"SELECT DISTINCT approval.id AS approval_request_id,approval.created_at,
                  CASE WHEN approval.decided_at<=$6 THEN approval.decided_at END AS decided_at
             FROM company_approval_requests approval
            WHERE approval.company_id=$1 AND approval.created_at<=$6
              AND (
                  EXISTS(
                      SELECT 1 FROM company_workflow_review_effort_receipts receipt
                       WHERE receipt.company_id=$1 AND receipt.workflow_id=$2
                         AND receipt.workflow_version=$3
                         AND receipt.approval_request_id=approval.id
                         AND receipt.recorded_at<=$6
                  )
                  OR (
                      approval.subject_type='task' AND EXISTS(
                          SELECT 1 FROM company_workflow_economics_run_events event
                           WHERE event.company_id=$1 AND event.workflow_id=$2
                             AND event.workflow_version=$3
                             AND event.task_id::text=approval.subject_id
                             AND event.occurred_at>=$4 AND event.occurred_at<$5
                             AND event.recorded_at<=$6
                      )
                  )
              )
            ORDER BY approval.created_at,approval.id"#,
    )
    .bind(query.company_id)
    .bind(query.workflow_id)
    .bind(&query.workflow_version)
    .bind(query.starts_at)
    .bind(query.ends_at)
    .bind(query.as_of)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let approvals = approval_rows
        .into_iter()
        .map(|row| ApprovalQueueEvent {
            approval_request_id: row.approval_request_id,
            created_at: row.created_at,
            decided_at: row.decided_at,
        })
        .collect::<Vec<_>>();
    Ok(summarize_human_review(&receipts, &approvals))
}

fn parse_method(value: &str) -> Result<MeasurementMethod, HumanReviewQueryError> {
    match value {
        "explicit_timer" => Ok(MeasurementMethod::ExplicitTimer),
        "operator_entered" => Ok(MeasurementMethod::OperatorEntered),
        "imported_duration" => Ok(MeasurementMethod::ImportedDuration),
        other => Err(HumanReviewQueryError::InvalidStoredValue {
            field: "measurement_method",
            value: other.into(),
        }),
    }
}

fn parse_confidence(value: &str) -> Result<ReviewConfidence, HumanReviewQueryError> {
    match value {
        "verified" => Ok(ReviewConfidence::Verified),
        "high" => Ok(ReviewConfidence::High),
        "medium" => Ok(ReviewConfidence::Medium),
        "low" => Ok(ReviewConfidence::Low),
        "unknown" => Ok(ReviewConfidence::Unknown),
        other => Err(HumanReviewQueryError::InvalidStoredValue {
            field: "confidence",
            value: other.into(),
        }),
    }
}

pub fn summarize_human_review(
    receipts: &[HumanEffortReceipt],
    approvals: &[ApprovalQueueEvent],
) -> HumanReviewSummary {
    let superseded: BTreeSet<_> = receipts
        .iter()
        .filter_map(|receipt| receipt.supersedes_id)
        .collect();
    let mut active: Vec<_> = receipts
        .iter()
        .filter(|receipt| !superseded.contains(&receipt.id))
        .collect();
    active.sort_by_key(|receipt| receipt.id);

    let mut intervals: Vec<_> = active
        .iter()
        .filter_map(
            |receipt| match (receipt.active_started_at, receipt.active_ended_at) {
                (Some(start), Some(end)) if end > start => Some((start, end)),
                _ => None,
            },
        )
        .collect();
    intervals.sort_by_key(|(start, end)| (*start, *end));
    let mut merged = Vec::<(DateTime<Utc>, DateTime<Utc>)>::new();
    for (start, end) in intervals {
        if let Some((_, current_end)) = merged.last_mut() {
            if start <= *current_end {
                if end > *current_end {
                    *current_end = end;
                }
                continue;
            }
        }
        merged.push((start, end));
    }
    let interval_seconds = merged.iter().fold(0_u64, |total, (start, end)| {
        total.saturating_add((*end - *start).num_seconds().max(0) as u64)
    });
    let entered_seconds = active
        .iter()
        .filter(|receipt| {
            receipt.active_started_at.is_none()
                && receipt.active_ended_at.is_none()
                && receipt.measurement_method == MeasurementMethod::OperatorEntered
        })
        .fold(0_u64, |total, receipt| {
            total.saturating_add(receipt.active_seconds)
        });
    let active_seconds =
        (!active.is_empty()).then(|| interval_seconds.saturating_add(entered_seconds));
    let confidence = active
        .iter()
        .map(|receipt| receipt.confidence)
        .max_by_key(|confidence| confidence_rank(*confidence))
        .unwrap_or(ReviewConfidence::Unknown);

    let mut known_total_seconds = 0_u64;
    let mut completed_count = 0_u64;
    let mut pending_count = 0_u64;
    let mut invalid_count = 0_u64;
    let mut approval_request_ids = Vec::new();
    for approval in approvals {
        approval_request_ids.push(approval.approval_request_id);
        match approval.decided_at {
            Some(decided_at) if decided_at >= approval.created_at => {
                known_total_seconds = known_total_seconds
                    .saturating_add((decided_at - approval.created_at).num_seconds().max(0) as u64);
                completed_count += 1;
            }
            Some(_) => invalid_count += 1,
            None => pending_count += 1,
        }
    }
    approval_request_ids.sort();
    approval_request_ids.dedup();

    HumanReviewSummary {
        active_seconds,
        active_receipt_ids: active.iter().map(|receipt| receipt.id).collect(),
        confidence,
        queue: QueueLatencySummary {
            total_seconds: (completed_count > 0).then_some(known_total_seconds),
            completed_count,
            pending_count,
            invalid_count,
            complete: !approvals.is_empty() && pending_count == 0 && invalid_count == 0,
            approval_request_ids,
        },
    }
}

fn confidence_rank(confidence: ReviewConfidence) -> u8 {
    match confidence {
        ReviewConfidence::Verified => 0,
        ReviewConfidence::High => 1,
        ReviewConfidence::Medium => 2,
        ReviewConfidence::Low => 3,
        ReviewConfidence::Unknown => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    fn at(hour: u32) -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, 1, hour, 0, 0).unwrap()
    }

    fn timer(start_hour: u32, end_hour: u32) -> HumanEffortReceipt {
        HumanEffortReceipt {
            id: Uuid::new_v4(),
            active_started_at: Some(at(start_hour)),
            active_ended_at: Some(at(end_hour)),
            active_seconds: (end_hour - start_hour) as u64 * 3600,
            measurement_method: MeasurementMethod::ExplicitTimer,
            confidence: ReviewConfidence::Verified,
            supersedes_id: None,
        }
    }

    #[test]
    fn missing_active_effort_is_unknown_even_when_queue_latency_is_known() {
        let approvals = vec![ApprovalQueueEvent {
            approval_request_id: Uuid::new_v4(),
            created_at: at(8),
            decided_at: Some(at(10)),
        }];
        let summary = summarize_human_review(&[], &approvals);
        assert_eq!(summary.active_seconds, None);
        assert_eq!(summary.queue.total_seconds, Some(7200));
        assert!(summary.queue.complete);
    }

    #[test]
    fn overlapping_timer_intervals_are_unioned_not_double_counted() {
        let first = timer(8, 10);
        let mut second = timer(9, 11);
        second.active_started_at = Some(at(9) + Duration::minutes(30));
        second.active_seconds = 5400;
        let summary = summarize_human_review(&[first, second], &[]);
        assert_eq!(summary.active_seconds, Some(10_800));
    }

    #[test]
    fn append_only_correction_replaces_the_superseded_duration() {
        let original = timer(8, 10);
        let mut correction = timer(8, 9);
        correction.supersedes_id = Some(original.id);
        let summary = summarize_human_review(&[original, correction.clone()], &[]);
        assert_eq!(summary.active_seconds, Some(3600));
        assert_eq!(summary.active_receipt_ids, vec![correction.id]);
    }

    #[test]
    fn pending_approval_keeps_queue_latency_partial_without_changing_active_effort() {
        let entered = HumanEffortReceipt {
            id: Uuid::new_v4(),
            active_started_at: None,
            active_ended_at: None,
            active_seconds: 900,
            measurement_method: MeasurementMethod::OperatorEntered,
            confidence: ReviewConfidence::Low,
            supersedes_id: None,
        };
        let approvals = vec![ApprovalQueueEvent {
            approval_request_id: Uuid::new_v4(),
            created_at: at(8),
            decided_at: None,
        }];
        let summary = summarize_human_review(&[entered], &approvals);
        assert_eq!(summary.active_seconds, Some(900));
        assert_eq!(summary.queue.pending_count, 1);
        assert!(!summary.queue.complete);
    }

    #[test]
    fn missing_queue_evidence_is_unknown_not_zero() {
        let summary = summarize_human_review(&[], &[]);
        assert_eq!(summary.queue.total_seconds, None);
    }

    #[tokio::test]
    async fn invalid_query_refuses_before_database_access() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://invalid:invalid@127.0.0.1:1/invalid")
            .unwrap();
        let now = Utc::now();
        let query = HumanReviewQuery {
            company_id: Uuid::new_v4(),
            workflow_id: Uuid::new_v4(),
            workflow_version: "v1".into(),
            starts_at: now,
            ends_at: now,
            as_of: now,
        };
        assert!(matches!(
            load_human_review_summary(&pool, &query).await,
            Err(HumanReviewQueryError::InvalidWindow)
        ));
    }

    #[test]
    fn stored_enum_parsing_fails_closed() {
        assert_eq!(
            parse_method("explicit_timer").unwrap(),
            MeasurementMethod::ExplicitTimer
        );
        assert!(matches!(
            parse_method("llm_inferred"),
            Err(HumanReviewQueryError::InvalidStoredValue { .. })
        ));
        assert!(matches!(
            parse_confidence("certain_because_model_said_so"),
            Err(HumanReviewQueryError::InvalidStoredValue { .. })
        ));
    }

    #[test]
    fn migration_contract_blocks_surveillance_and_queue_as_labor() {
        let migration =
            include_str!("../../../migrations/20260729030000__workflow_economics_human_effort.sql");
        for forbidden in [
            "'keystrokes'",
            "'window_title'",
            "'clipboard'",
            "'screen_capture'",
            "'raw_activity'",
        ] {
            assert!(migration.contains(forbidden));
        }
        assert!(migration.contains("human-review effort receipts are append-only"));
        assert!(!migration.contains("decided_at-created_at"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn postgres_review_effort_is_tenant_safe_append_only_and_separate_from_queue(
        pool: PgPool,
    ) {
        async fn company(pool: &PgPool, label: &str) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
            )
            .bind(format!("review-{label}-{}", Uuid::new_v4()))
            .bind(format!("Review {label}"))
            .fetch_one(pool)
            .await
            .unwrap()
        }
        async fn workflow_task_run(
            pool: &PgPool,
            company_id: Uuid,
            key: &str,
        ) -> (Uuid, Uuid, Uuid) {
            let workflow_id = sqlx::query_scalar(
                "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,$2,'Review') RETURNING id",
            )
            .bind(company_id)
            .bind(key)
            .fetch_one(pool)
            .await
            .unwrap();
            let task_id = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Review task',1) RETURNING id",
            )
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap();
            let run_id = sqlx::query_scalar(
                "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
            )
            .bind(company_id)
            .bind(task_id)
            .fetch_one(pool)
            .await
            .unwrap();
            (workflow_id, task_id, run_id)
        }

        let company_a = company(&pool, "a").await;
        let company_b = company(&pool, "b").await;
        let (workflow_a, task_a, run_a) = workflow_task_run(&pool, company_a, "review").await;
        let (workflow_b, _, _) = workflow_task_run(&pool, company_b, "review").await;
        let started = Utc::now() - Duration::hours(2);
        let ended = started + Duration::minutes(10);
        let approval_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_approval_requests(
                   company_id,risk_domain,risk_level,action_type,subject_type,
                   subject_id,status,created_at,decided_at)
               VALUES($1,'workflow','high','review','task',$2,'approved',$3,$4)
               RETURNING id"#,
        )
        .bind(company_a)
        .bind(task_a.to_string())
        .bind(started - Duration::hours(1))
        .bind(started)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_review_effort_receipts(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   approval_request_id,reviewer_subject_hash,reviewer_role,
                   measurement_method,active_started_at,active_ended_at,active_seconds,
                   provenance,confidence,source_type,source_id,idempotency_key,
                   retention_until)
               VALUES($1,$2,'v1',$3,$4,$5,$6,'finance_reviewer','explicit_timer',
                      $7,$8,600,'observed','verified','timer',$9,$10,$11)
               RETURNING id"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(task_a)
        .bind(run_a)
        .bind(approval_id)
        .bind("a".repeat(64))
        .bind(started)
        .bind(ended)
        .bind(format!("timer:{}", Uuid::new_v4()))
        .bind(format!("review:{}", Uuid::new_v4()))
        .bind(Utc::now() + Duration::days(30))
        .fetch_one(&pool)
        .await
        .unwrap();

        let query_a = HumanReviewQuery {
            company_id: company_a,
            workflow_id: workflow_a,
            workflow_version: "v1".into(),
            starts_at: started - Duration::hours(2),
            ends_at: ended + Duration::hours(1),
            as_of: Utc::now() + Duration::seconds(1),
        };
        let summary = load_human_review_summary(&pool, &query_a).await.unwrap();
        assert_eq!(summary.active_seconds, Some(600));
        assert_eq!(summary.queue.total_seconds, Some(3600));
        assert_ne!(summary.active_seconds, summary.queue.total_seconds);

        let other = load_human_review_summary(
            &pool,
            &HumanReviewQuery {
                company_id: company_b,
                workflow_id: workflow_b,
                ..query_a.clone()
            },
        )
        .await
        .unwrap();
        assert_eq!(other.active_seconds, None);
        assert_eq!(other.queue.total_seconds, None);

        let mut runtime = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_a)
            .execute(&mut *runtime)
            .await
            .unwrap();
        let visible_a: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_workflow_review_effort_receipts WHERE company_id=$1",
        )
        .bind(company_a)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        let visible_b: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_workflow_review_effort_receipts WHERE company_id=$1",
        )
        .bind(company_b)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        assert_eq!(visible_a, 1);
        assert_eq!(visible_b, 0);
        runtime.rollback().await.unwrap();

        let overlap = sqlx::query(
            r#"INSERT INTO company_workflow_review_effort_receipts(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   reviewer_subject_hash,reviewer_role,measurement_method,
                   active_started_at,active_ended_at,active_seconds,provenance,
                   confidence,source_type,source_id,idempotency_key,retention_until)
               VALUES($1,$2,'v1',$3,$4,$5,'finance_reviewer','explicit_timer',
                      $6,$7,300,'observed','verified','timer',$8,$9,$10)"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(task_a)
        .bind(run_a)
        .bind("a".repeat(64))
        .bind(started + Duration::minutes(5))
        .bind(ended)
        .bind(format!("timer:{}", Uuid::new_v4()))
        .bind(format!("review:{}", Uuid::new_v4()))
        .bind(Utc::now() + Duration::days(30))
        .execute(&pool)
        .await;
        assert!(overlap.is_err());
        let mutation = sqlx::query(
            "UPDATE company_workflow_review_effort_receipts SET active_seconds=1 WHERE id=$1",
        )
        .bind(receipt_id)
        .execute(&pool)
        .await;
        assert!(mutation.is_err());

        let cross_tenant = sqlx::query(
            r#"INSERT INTO company_workflow_review_effort_receipts(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   reviewer_subject_hash,reviewer_role,measurement_method,active_seconds,
                   provenance,confidence,source_type,source_id,idempotency_key,retention_until)
               VALUES($1,$2,'v1',$3,$4,$5,'reviewer','operator_entered',60,
                      'operator_supplied','low','manual','cross','cross',$6)"#,
        )
        .bind(company_b)
        .bind(workflow_a)
        .bind(task_a)
        .bind(run_a)
        .bind("b".repeat(64))
        .bind(Utc::now() + Duration::days(30))
        .execute(&pool)
        .await;
        assert!(cross_tenant.is_err());
    }
}
