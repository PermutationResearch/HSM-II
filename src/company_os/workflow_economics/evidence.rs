//! Immutable, as-of evidence snapshots for workflow economics.

use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgRow, types::BigDecimal, types::Json as SqlxJson, FromRow, PgPool, Row};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSnapshotRequest {
    pub company_id: Uuid,
    pub workflow_key: String,
    pub workflow_version: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
    pub cohort_key: String,
    pub reporting_currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowEvidenceSnapshot {
    pub snapshot_id: Uuid,
    pub company_id: Uuid,
    pub workflow_id: Uuid,
    pub workflow_key: String,
    pub workflow_version: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
    pub cohort_key: String,
    pub reporting_currency: String,
    pub request_digest: String,
    pub evidence_digest: String,
    pub evidence: SnapshotEvidence,
    pub quality: SnapshotQuality,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotEvidence {
    pub admitted_runs: u64,
    pub attempted_runs: u64,
    pub terminal_runs: u64,
    pub successful_runs: u64,
    pub failed_runs: u64,
    pub cancelled_runs: u64,
    pub retried_runs: u64,
    pub recovered_runs: u64,
    pub reconciled_runs: u64,
    pub reopened_generations: u64,
    pub censored_runs: u64,
    pub outcomes: Vec<OutcomeLineage>,
    pub spend: Vec<SpendLineage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeLineage {
    pub event_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub terminal_generation: i64,
    pub outcome: String,
    pub outcome_code: String,
    pub source_table: String,
    pub source_id: Uuid,
    pub source_digest: String,
    pub occurred_at: DateTime<Utc>,
    pub reconciled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendLineage {
    pub spend_event_id: Uuid,
    pub link_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub company_agent_id: Option<Uuid>,
    pub kind: String,
    pub amount: String,
    pub currency: String,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotExclusion {
    pub source_kind: String,
    pub source_id: Uuid,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotQuality {
    pub latest_source_at: Option<DateTime<Utc>>,
    pub outcome_source_count: u64,
    pub spend_source_count: u64,
    pub exclusions: Vec<SnapshotExclusion>,
    pub unresolved_spend_count: u64,
    pub mixed_unit_spend_count: u64,
    pub source_digest_mismatch_count: u64,
}

impl WorkflowEvidenceSnapshot {
    pub fn request(&self) -> EvidenceSnapshotRequest {
        EvidenceSnapshotRequest {
            company_id: self.company_id,
            workflow_key: self.workflow_key.clone(),
            workflow_version: self.workflow_version.clone(),
            starts_at: self.starts_at,
            ends_at: self.ends_at,
            as_of: self.as_of,
            cohort_key: self.cohort_key.clone(),
            reporting_currency: self.reporting_currency.clone(),
        }
    }

    pub fn recomputed_digests(&self) -> (String, String) {
        snapshot_digests(&self.request(), &self.evidence, &self.quality)
    }

    pub fn has_valid_digests(&self) -> bool {
        let (request_digest, evidence_digest) = self.recomputed_digests();
        self.request_digest == request_digest && self.evidence_digest == evidence_digest
    }
}

pub fn snapshot_digests(
    request: &EvidenceSnapshotRequest,
    evidence: &SnapshotEvidence,
    quality: &SnapshotQuality,
) -> (String, String) {
    (
        canonical_digest(request),
        canonical_digest(&(request, evidence, quality)),
    )
}

#[derive(Debug)]
pub enum EvidenceSnapshotError {
    InvalidRequest(String),
    WorkflowNotFound,
    InvalidStoredSnapshot(String),
    Database(sqlx::Error),
}

impl std::fmt::Display for EvidenceSnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(detail) => {
                write!(formatter, "invalid evidence snapshot request: {detail}")
            }
            Self::WorkflowNotFound => formatter.write_str("workflow not found in company"),
            Self::InvalidStoredSnapshot(detail) => {
                write!(formatter, "stored evidence snapshot is malformed: {detail}")
            }
            Self::Database(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for EvidenceSnapshotError {}

impl From<sqlx::Error> for EvidenceSnapshotError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Debug, Clone, FromRow)]
struct EventRow {
    id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    terminal_generation: i64,
    event_kind: String,
    outcome_code: Option<String>,
    source_table: String,
    source_id: Uuid,
    source_digest: String,
    occurred_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow)]
struct SpendRow {
    link_id: Uuid,
    spend_event_id: Uuid,
    link_source_digest: String,
    task_id: Uuid,
    run_id: Uuid,
    spend_task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    agent_identity_status: String,
    kind: String,
    amount: BigDecimal,
    unit: String,
    created_at: DateTime<Utc>,
}

pub async fn materialize_evidence_snapshot(
    pool: &PgPool,
    request: &EvidenceSnapshotRequest,
) -> Result<WorkflowEvidenceSnapshot, EvidenceSnapshotError> {
    // Reject invalid input before rounding. Then use the same window for
    // selection, locking, hashing and reload as the PostgreSQL timestamp columns.
    validate_request(request)?;
    let stored = EvidenceSnapshotRequest {
        starts_at: request.starts_at.trunc_subsecs(6),
        ends_at: request.ends_at.trunc_subsecs(6),
        as_of: request.as_of.trunc_subsecs(6),
        ..request.clone()
    };
    let request = &stored;
    match materialize_evidence_snapshot_once(pool, request).await {
        // Under READ COMMITTED an event committed between this builder's
        // aggregation SELECT and its INSERT makes the grounding trigger
        // refuse the now-stale honest snapshot (fail closed). One re-read
        // resolves it; a second refusal is a real integrity error.
        Err(error) if is_grounding_race(&error) => {
            materialize_evidence_snapshot_once(pool, request).await
        }
        result => result,
    }
}

fn is_grounding_race(error: &EvidenceSnapshotError) -> bool {
    let EvidenceSnapshotError::Database(sqlx::Error::Database(db)) = error else {
        return false;
    };
    db.code().as_deref() == Some("23514")
        && db.message().contains("do not match the run-event ledger")
}

async fn materialize_evidence_snapshot_once(
    pool: &PgPool,
    request: &EvidenceSnapshotRequest,
) -> Result<WorkflowEvidenceSnapshot, EvidenceSnapshotError> {
    validate_request(request)?;
    let request_digest = canonical_digest(request);
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, request.company_id).await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.workflow-economics.snapshot.v1'),hashtext($1))",
    )
    .bind(&request_digest)
    .execute(&mut *tx)
    .await?;

    if let Some(snapshot) = load_snapshot(&mut tx, request.company_id, &request_digest).await? {
        tx.commit().await?;
        return Ok(snapshot);
    }

    let workflow = sqlx::query(
        "SELECT id,workflow_key FROM company_workflow_states WHERE company_id=$1 AND workflow_key=$2",
    )
    .bind(request.company_id)
    .bind(&request.workflow_key)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(EvidenceSnapshotError::WorkflowNotFound)?;
    let workflow_id: Uuid = workflow.get("id");

    let events = sqlx::query_as::<_, EventRow>(
        r#"SELECT id,task_id,run_id,terminal_generation,event_kind,outcome_code,
                  source_table,source_id,source_digest,occurred_at
             FROM company_workflow_economics_run_events
            WHERE company_id=$1 AND workflow_id=$2 AND workflow_version=$3
              AND occurred_at >= $4 AND occurred_at < $5
              AND occurred_at <= $6 AND recorded_at <= $6
            ORDER BY occurred_at,id"#,
    )
    .bind(request.company_id)
    .bind(workflow_id)
    .bind(&request.workflow_version)
    .bind(request.starts_at)
    .bind(request.ends_at)
    .bind(request.as_of)
    .fetch_all(&mut *tx)
    .await?;

    let spend = sqlx::query_as::<_, SpendRow>(
        r#"SELECT link.id AS link_id,spend.id AS spend_event_id,
                  link.source_digest AS link_source_digest,
                  event.task_id,event.run_id,spend.task_id AS spend_task_id,
                  spend.company_agent_id,spend.agent_identity_status,
                  spend.kind,spend.amount,spend.unit,spend.created_at
             FROM company_workflow_economics_spend_links link
             JOIN company_workflow_economics_run_events event
               ON event.company_id=link.company_id AND event.id=link.run_event_id
             JOIN spend_events spend
               ON spend.company_id=link.company_id AND spend.id=link.spend_event_id
            WHERE link.company_id=$1 AND event.workflow_id=$2
              AND event.workflow_version=$3
              AND event.occurred_at >= $4 AND event.occurred_at < $5
              AND event.recorded_at <= $6 AND link.recorded_at <= $6
              AND link.occurred_at <= $6 AND spend.created_at <= $6
            ORDER BY spend.created_at,spend.id"#,
    )
    .bind(request.company_id)
    .bind(workflow_id)
    .bind(&request.workflow_version)
    .bind(request.starts_at)
    .bind(request.ends_at)
    .bind(request.as_of)
    .fetch_all(&mut *tx)
    .await?;

    let (evidence, quality) = assemble_evidence(request, events, spend);
    let evidence_digest = canonical_digest(&(request, &evidence, &quality));
    let snapshot_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO company_workflow_economics_snapshots(
               id,company_id,workflow_id,workflow_version,starts_at,ends_at,as_of,
               cohort_key,reporting_currency,request_digest,evidence_digest,evidence,quality)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(snapshot_id)
    .bind(request.company_id)
    .bind(workflow_id)
    .bind(&request.workflow_version)
    .bind(request.starts_at)
    .bind(request.ends_at)
    .bind(request.as_of)
    .bind(&request.cohort_key)
    .bind(&request.reporting_currency)
    .bind(&request_digest)
    .bind(&evidence_digest)
    .bind(SqlxJson(&evidence))
    .bind(SqlxJson(&quality))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(WorkflowEvidenceSnapshot {
        snapshot_id,
        company_id: request.company_id,
        workflow_id,
        workflow_key: request.workflow_key.clone(),
        workflow_version: request.workflow_version.clone(),
        starts_at: request.starts_at,
        ends_at: request.ends_at,
        as_of: request.as_of,
        cohort_key: request.cohort_key.clone(),
        reporting_currency: request.reporting_currency.clone(),
        request_digest,
        evidence_digest,
        evidence,
        quality,
    })
}

async fn load_snapshot(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    request_digest: &str,
) -> Result<Option<WorkflowEvidenceSnapshot>, EvidenceSnapshotError> {
    let row = sqlx::query(
        r#"SELECT snapshot.id,snapshot.company_id,snapshot.workflow_id,
                  workflow.workflow_key,snapshot.workflow_version,snapshot.starts_at,
                  snapshot.ends_at,snapshot.as_of,snapshot.cohort_key,snapshot.reporting_currency,
                  snapshot.request_digest,snapshot.evidence_digest,
                  snapshot.evidence,snapshot.quality
             FROM company_workflow_economics_snapshots snapshot
             JOIN company_workflow_states workflow
               ON workflow.company_id=snapshot.company_id AND workflow.id=snapshot.workflow_id
            WHERE snapshot.company_id=$1 AND snapshot.request_digest=$2"#,
    )
    .bind(company_id)
    .bind(request_digest)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(snapshot_from_row).transpose()?)
}

pub async fn load_evidence_snapshot_by_id_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Option<WorkflowEvidenceSnapshot>, EvidenceSnapshotError> {
    let row = sqlx::query(
        r#"SELECT snapshot.id,snapshot.company_id,snapshot.workflow_id,
                  workflow.workflow_key,snapshot.workflow_version,snapshot.starts_at,
                  snapshot.ends_at,snapshot.as_of,snapshot.cohort_key,snapshot.reporting_currency,
                  snapshot.request_digest,snapshot.evidence_digest,
                  snapshot.evidence,snapshot.quality
             FROM company_workflow_economics_snapshots snapshot
             JOIN company_workflow_states workflow
               ON workflow.company_id=snapshot.company_id AND workflow.id=snapshot.workflow_id
            WHERE snapshot.company_id=$1 AND snapshot.id=$2"#,
    )
    .bind(company_id)
    .bind(snapshot_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(snapshot_from_row).transpose()?)
}

fn snapshot_from_row(row: PgRow) -> Result<WorkflowEvidenceSnapshot, sqlx::Error> {
    let evidence: SqlxJson<SnapshotEvidence> = row.try_get("evidence")?;
    let quality: SqlxJson<SnapshotQuality> = row.try_get("quality")?;
    Ok(WorkflowEvidenceSnapshot {
        snapshot_id: row.try_get("id")?,
        company_id: row.try_get("company_id")?,
        workflow_id: row.try_get("workflow_id")?,
        workflow_key: row.try_get("workflow_key")?,
        workflow_version: row.try_get("workflow_version")?,
        starts_at: row.try_get("starts_at")?,
        ends_at: row.try_get("ends_at")?,
        as_of: row.try_get("as_of")?,
        cohort_key: row.try_get("cohort_key")?,
        reporting_currency: row.try_get("reporting_currency")?,
        request_digest: row.try_get("request_digest")?,
        evidence_digest: row.try_get("evidence_digest")?,
        evidence: evidence.0,
        quality: quality.0,
    })
}

fn assemble_evidence(
    request: &EvidenceSnapshotRequest,
    events: Vec<EventRow>,
    spend_rows: Vec<SpendRow>,
) -> (SnapshotEvidence, SnapshotQuality) {
    let distinct_runs = |kind: &str| -> u64 {
        events
            .iter()
            .filter(|event| event.event_kind == kind)
            .map(|event| event.run_id)
            .collect::<BTreeSet<_>>()
            .len() as u64
    };
    let reopened: BTreeSet<_> = events
        .iter()
        .filter(|event| event.event_kind == "reopened")
        .map(|event| (event.task_id, event.terminal_generation))
        .collect();
    let reconciled: BTreeSet<_> = events
        .iter()
        .filter(|event| event.event_kind == "reconciled")
        .map(|event| (event.task_id, event.terminal_generation))
        .collect();
    let mut latest_terminal: BTreeMap<(Uuid, i64), &EventRow> = BTreeMap::new();
    for event in events.iter().filter(|event| {
        matches!(
            event.event_kind.as_str(),
            "terminal_success" | "terminal_failure" | "cancelled"
        )
    }) {
        if reopened.contains(&(event.task_id, event.terminal_generation)) {
            continue;
        }
        latest_terminal
            .entry((event.task_id, event.terminal_generation))
            .and_modify(|current| {
                if (event.occurred_at, event.id) > (current.occurred_at, current.id) {
                    *current = event;
                }
            })
            .or_insert(event);
    }
    let outcomes: Vec<_> = latest_terminal
        .values()
        .map(|event| OutcomeLineage {
            event_id: event.id,
            task_id: event.task_id,
            run_id: event.run_id,
            terminal_generation: event.terminal_generation,
            outcome: event.event_kind.trim_start_matches("terminal_").into(),
            outcome_code: event.outcome_code.clone().unwrap_or_default(),
            source_table: event.source_table.clone(),
            source_id: event.source_id,
            source_digest: event.source_digest.clone(),
            occurred_at: event.occurred_at,
            reconciled: reconciled.contains(&(event.task_id, event.terminal_generation)),
        })
        .collect();
    let terminal_run_ids: BTreeSet<_> = outcomes.iter().map(|outcome| outcome.run_id).collect();
    let attempted_run_ids: BTreeSet<_> = events
        .iter()
        .filter(|event| event.event_kind == "attempt_started")
        .map(|event| event.run_id)
        .collect();

    let mut exclusions = Vec::new();
    let mut spend = Vec::new();
    for row in spend_rows {
        let code = if !terminal_run_ids.contains(&row.run_id) {
            Some("non_definitive_run")
        } else if row.spend_task_id != Some(row.task_id) {
            Some("task_identity_mismatch")
        } else if row.agent_identity_status == "unresolved" {
            Some("unresolved_agent_identity")
        } else if !row.unit.eq_ignore_ascii_case(&request.reporting_currency) {
            Some("mixed_unit")
        } else if spend_source_digest(request.company_id, &row) != row.link_source_digest {
            Some("source_digest_mismatch")
        } else {
            None
        };
        if let Some(code) = code {
            exclusions.push(SnapshotExclusion {
                source_kind: "spend_event".into(),
                source_id: row.spend_event_id,
                code: code.into(),
            });
        } else {
            spend.push(SpendLineage {
                spend_event_id: row.spend_event_id,
                link_id: row.link_id,
                task_id: row.task_id,
                run_id: row.run_id,
                company_agent_id: row.company_agent_id,
                kind: row.kind,
                amount: row.amount.to_string(),
                currency: request.reporting_currency.clone(),
                occurred_at: row.created_at,
            });
        }
    }
    exclusions.sort_by_key(|item| (item.code.clone(), item.source_id));
    let latest_source_at = events
        .iter()
        .map(|event| event.occurred_at)
        .chain(spend.iter().map(|item| item.occurred_at))
        .max();
    let successful_runs = outcomes
        .iter()
        .filter(|outcome| outcome.outcome == "success")
        .count() as u64;
    let failed_runs = outcomes
        .iter()
        .filter(|outcome| outcome.outcome == "failure")
        .count() as u64;
    let cancelled_runs = outcomes
        .iter()
        .filter(|outcome| outcome.outcome == "cancelled")
        .count() as u64;
    let censored_runs = attempted_run_ids.difference(&terminal_run_ids).count() as u64;
    let quality = SnapshotQuality {
        latest_source_at,
        outcome_source_count: outcomes.len() as u64,
        spend_source_count: spend.len() as u64,
        unresolved_spend_count: exclusions
            .iter()
            .filter(|item| item.code == "unresolved_agent_identity")
            .count() as u64,
        mixed_unit_spend_count: exclusions
            .iter()
            .filter(|item| item.code == "mixed_unit")
            .count() as u64,
        source_digest_mismatch_count: exclusions
            .iter()
            .filter(|item| item.code == "source_digest_mismatch")
            .count() as u64,
        exclusions,
    };
    (
        SnapshotEvidence {
            admitted_runs: distinct_runs("admitted"),
            attempted_runs: attempted_run_ids.len() as u64,
            terminal_runs: outcomes.len() as u64,
            successful_runs,
            failed_runs,
            cancelled_runs,
            retried_runs: distinct_runs("retry"),
            recovered_runs: distinct_runs("recovery"),
            reconciled_runs: distinct_runs("reconciled"),
            reopened_generations: reopened.len() as u64,
            censored_runs,
            outcomes,
            spend,
        },
        quality,
    )
}

fn validate_request(request: &EvidenceSnapshotRequest) -> Result<(), EvidenceSnapshotError> {
    if request.company_id.is_nil()
        || request.workflow_key.trim().is_empty()
        || request.workflow_version.trim().is_empty()
        || request.cohort_key.trim().is_empty()
        || request.starts_at >= request.ends_at
        || request.ends_at > request.as_of
        || request.reporting_currency.len() != 3
        || !request
            .reporting_currency
            .bytes()
            .all(|byte| byte.is_ascii_uppercase())
    {
        return Err(EvidenceSnapshotError::InvalidRequest(
            "identity, window, cohort, or reporting currency is invalid".into(),
        ));
    }
    Ok(())
}

fn canonical_digest<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("snapshot contract values serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn spend_source_digest(company_id: Uuid, row: &SpendRow) -> String {
    canonical_spend_source_digest(
        company_id,
        row.spend_event_id,
        row.spend_task_id,
        row.company_agent_id,
        &row.kind,
        &row.amount.to_string(),
        &row.unit,
        row.created_at,
    )
}

/// Produces the digest a spend-link writer must bind to the immutable source row.
pub fn canonical_spend_source_digest(
    company_id: Uuid,
    spend_event_id: Uuid,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    kind: &str,
    amount: &str,
    unit: &str,
    created_at: DateTime<Utc>,
) -> String {
    let canonical = (
        company_id,
        spend_event_id,
        task_id,
        company_agent_id,
        kind,
        amount,
        unit.to_ascii_lowercase(),
        created_at.trunc_subsecs(6),
    );
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical).unwrap())
    )
}

/// Shared live-test seeding for workflow-economics evidence. The snapshot
/// grounding trigger (migration 20260730040000) refuses fabricated snapshots,
/// so every test snapshot must be materialized from real, source-guarded
/// events; this module is the one place tests build that lineage.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use chrono::Duration;
    use sqlx::PgPool;

    pub(crate) struct SeededRun {
        pub task_id: Uuid,
        pub agent_id: Uuid,
        pub terminal_event_id: Uuid,
    }

    /// Next free per-company sequence usable for both a task display number
    /// and a terminal-receipt chain position.
    pub(crate) async fn next_lineage_sequence(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            r#"SELECT greatest(
                   coalesce((SELECT max(display_number) FROM tasks WHERE company_id=$1),99),
                   coalesce((SELECT max(sequence) FROM company_terminal_receipts WHERE company_id=$1),99)
               ) + 1"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Seeds one settled workflow run under an existing workflow row: task,
    /// agent, successful agent run, hash-chained terminal receipt, and the
    /// admitted/attempt_started/terminal_success events. `sequence` must be
    /// unique per company (it is used for the task display number and the
    /// receipt chain position).
    pub(crate) async fn seed_settled_workflow_run(
        pool: &PgPool,
        company_id: Uuid,
        workflow_id: Uuid,
        workflow_version: &str,
        sequence: i64,
        occurred_at: DateTime<Utc>,
    ) -> SeededRun {
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Economics task','done',$2) RETURNING id",
        )
        .bind(company_id)
        .bind(sequence)
        .fetch_one(pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name) VALUES($1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("worker-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
               VALUES($1,$2,$3,'success',$4,$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(agent_id)
        .bind(occurred_at)
        .fetch_one(pool)
        .await
        .unwrap();
        let previous_hash: String = sqlx::query_scalar(
            "SELECT coalesce((SELECT receipt_hash FROM company_terminal_receipts WHERE company_id=$1 AND sequence=$2-1),repeat('0',64))",
        )
        .bind(company_id)
        .bind(sequence)
        .fetch_one(pool)
        .await
        .unwrap();
        let receipt_id = Uuid::new_v4();
        let receipt_hash: String = sqlx::query_scalar(
            r#"SELECT company_terminal_receipt_hash(
                   $1,$2,$3,$4,$5,1,'done','terminal_settled',$6,'{}'::jsonb)"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(sequence)
        .bind(task_id)
        .bind(run_id)
        .bind(&previous_hash)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_terminal_receipts(
                   id,company_id,sequence,task_id,run_id,terminal_generation,
                   terminal_state,receipt_kind,previous_hash,receipt_hash,payload,created_at)
               VALUES($1,$2,$3,$4,$5,1,'done','terminal_settled',$6,$7,'{}'::jsonb,$8)"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(sequence)
        .bind(task_id)
        .bind(run_id)
        .bind(&previous_hash)
        .bind(&receipt_hash)
        .bind(occurred_at + Duration::seconds(2))
        .execute(pool)
        .await
        .unwrap();
        let mut terminal_event_id = Uuid::nil();
        for (kind, offset, outcome, source_table, source_id, source_digest) in [
            (
                "admitted",
                0_i64,
                None,
                "agent_runs",
                run_id,
                "a".repeat(64),
            ),
            (
                "attempt_started",
                1_i64,
                None,
                "agent_runs",
                run_id,
                "a".repeat(64),
            ),
            (
                "terminal_success",
                2_i64,
                Some("settled_success"),
                "company_terminal_receipts",
                receipt_id,
                receipt_hash.clone(),
            ),
        ] {
            let event_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_workflow_economics_run_events(
                       company_id,workflow_id,workflow_version,task_id,run_id,
                       terminal_generation,event_kind,outcome_code,source_table,
                       source_id,source_digest,idempotency_key,occurred_at,recorded_at)
                   VALUES($1,$2,$3,$4,$5,1,$6,$7,$8,$9,$10,$11,$12,$12) RETURNING id"#,
            )
            .bind(company_id)
            .bind(workflow_id)
            .bind(workflow_version)
            .bind(task_id)
            .bind(run_id)
            .bind(kind)
            .bind(outcome)
            .bind(source_table)
            .bind(source_id)
            .bind(source_digest)
            .bind(format!("{run_id}:{kind}"))
            .bind(occurred_at + Duration::seconds(offset))
            .fetch_one(pool)
            .await
            .unwrap();
            if kind == "terminal_success" {
                terminal_event_id = event_id;
            }
        }
        SeededRun {
            task_id,
            agent_id,
            terminal_event_id,
        }
    }

    /// Links one settled spend event to a seeded run's terminal event with a
    /// canonical source digest, so snapshot spend lineage grounds to reality.
    pub(crate) async fn seed_spend_link(
        pool: &PgPool,
        company_id: Uuid,
        run: &SeededRun,
        amount: &str,
        unit: &str,
        occurred_at: DateTime<Utc>,
    ) -> Uuid {
        let spend_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO spend_events(
                   company_id,task_id,company_agent_id,agent_ref,kind,amount,unit,created_at)
               VALUES($1,$2,$3,'worker','llm',$4::numeric,$5,$6) RETURNING id"#,
        )
        .bind(company_id)
        .bind(run.task_id)
        .bind(run.agent_id)
        .bind(amount)
        .bind(unit)
        .bind(occurred_at)
        .fetch_one(pool)
        .await
        .unwrap();
        let digest = canonical_spend_source_digest(
            company_id,
            spend_id,
            Some(run.task_id),
            Some(run.agent_id),
            "llm",
            amount,
            unit,
            occurred_at,
        );
        sqlx::query(
            r#"INSERT INTO company_workflow_economics_spend_links(
                   company_id,run_event_id,spend_event_id,source_digest,
                   idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,$3,$4,$5,$6,$6)"#,
        )
        .bind(company_id)
        .bind(run.terminal_event_id)
        .bind(spend_id)
        .bind(digest)
        .bind(format!("spend:{spend_id}"))
        .bind(occurred_at)
        .execute(pool)
        .await
        .unwrap();
        spend_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn event(kind: &str, run_id: Uuid, task_id: Uuid, generation: i64, minute: i64) -> EventRow {
        EventRow {
            id: Uuid::new_v4(),
            task_id,
            run_id,
            terminal_generation: generation,
            event_kind: kind.into(),
            outcome_code: kind.starts_with("terminal_").then(|| kind.into()),
            source_table: "agent_runs".into(),
            source_id: Uuid::new_v4(),
            source_digest: "a".repeat(64),
            occurred_at: DateTime::from_timestamp(1_800_000_000 + minute * 60, 0).unwrap(),
        }
    }

    fn request() -> EvidenceSnapshotRequest {
        EvidenceSnapshotRequest {
            company_id: Uuid::new_v4(),
            workflow_key: "invoice".into(),
            workflow_version: "v1".into(),
            starts_at: DateTime::from_timestamp(1_799_999_000, 0).unwrap(),
            ends_at: DateTime::from_timestamp(1_800_010_000, 0).unwrap(),
            as_of: DateTime::from_timestamp(1_800_020_000, 0).unwrap(),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        }
    }

    async fn insert_company(pool: &PgPool, suffix: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(format!("economics-{suffix}-{}", Uuid::new_v4()))
            .bind(format!("Economics {suffix}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn insert_fixture(
        pool: &PgPool,
        company_id: Uuid,
        workflow_key: &str,
        occurred_at: DateTime<Utc>,
    ) -> (Uuid, Uuid, Uuid, Uuid) {
        let workflow_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,$2,'Economics workflow') RETURNING id",
        )
        .bind(company_id)
        .bind(workflow_key)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Economics task','done',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name) VALUES($1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("worker-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
               VALUES($1,$2,$3,'success',$4,$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(agent_id)
        .bind(occurred_at)
        .fetch_one(pool)
        .await
        .unwrap();
        let receipt_id = Uuid::new_v4();
        let previous_hash = "0".repeat(64);
        let receipt_hash: String = sqlx::query_scalar(
            r#"SELECT company_terminal_receipt_hash(
                   $1,$2,1,$3,$4,1,'done','terminal_settled',$5,'{}'::jsonb)"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&previous_hash)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_terminal_receipts(
                   id,company_id,sequence,task_id,run_id,terminal_generation,
                   terminal_state,receipt_kind,previous_hash,receipt_hash,payload,created_at)
               VALUES($1,$2,1,$3,$4,1,'done','terminal_settled',$5,$6,'{}'::jsonb,$7)"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&previous_hash)
        .bind(&receipt_hash)
        .bind(occurred_at + Duration::seconds(2))
        .execute(pool)
        .await
        .unwrap();
        for (kind, offset, outcome, source_table, source_id, source_digest) in [
            (
                "admitted",
                0_i64,
                None,
                "agent_runs",
                run_id,
                "a".repeat(64),
            ),
            (
                "attempt_started",
                1_i64,
                None,
                "agent_runs",
                run_id,
                "a".repeat(64),
            ),
            (
                "terminal_success",
                2_i64,
                Some("settled_success"),
                "company_terminal_receipts",
                receipt_id,
                receipt_hash,
            ),
        ] {
            sqlx::query(
                r#"INSERT INTO company_workflow_economics_run_events(
                       company_id,workflow_id,workflow_version,task_id,run_id,
                       terminal_generation,event_kind,outcome_code,source_table,
                       source_id,source_digest,idempotency_key,occurred_at,recorded_at)
                   VALUES($1,$2,'v1',$3,$4,1,$5,$6,$7,$8,$9,$10,$11,$11)"#,
            )
            .bind(company_id)
            .bind(workflow_id)
            .bind(task_id)
            .bind(run_id)
            .bind(kind)
            .bind(outcome)
            .bind(source_table)
            .bind(source_id)
            .bind(source_digest)
            .bind(format!("{run_id}:{kind}"))
            .bind(occurred_at + Duration::seconds(offset))
            .execute(pool)
            .await
            .unwrap();
        }
        (workflow_id, task_id, run_id, agent_id)
    }

    #[test]
    fn duplicate_terminal_receipts_and_reconciliation_do_not_inflate_volume() {
        let req = request();
        let task = Uuid::new_v4();
        let run = Uuid::new_v4();
        let events = vec![
            event("attempt_started", run, task, 1, 0),
            event("terminal_success", run, task, 1, 1),
            event("terminal_success", run, task, 1, 2),
            event("reconciled", run, task, 1, 3),
        ];
        let (evidence, _) = assemble_evidence(&req, events, vec![]);
        assert_eq!(evidence.attempted_runs, 1);
        assert_eq!(evidence.terminal_runs, 1);
        assert_eq!(evidence.successful_runs, 1);
        assert_eq!(evidence.reconciled_runs, 1);
        assert!(evidence.outcomes[0].reconciled);
    }

    #[test]
    fn reopened_generation_is_excluded_and_unsettled_attempt_is_censored() {
        let req = request();
        let task = Uuid::new_v4();
        let run = Uuid::new_v4();
        let events = vec![
            event("attempt_started", run, task, 1, 0),
            event("terminal_success", run, task, 1, 1),
            event("reopened", run, task, 1, 2),
        ];
        let (evidence, _) = assemble_evidence(&req, events, vec![]);
        assert_eq!(evidence.terminal_runs, 0);
        assert_eq!(evidence.successful_runs, 0);
        assert_eq!(evidence.reopened_generations, 1);
        assert_eq!(evidence.censored_runs, 1);
    }

    #[test]
    fn request_digest_is_stable_and_company_scoped() {
        let first = request();
        let mut other_company = first.clone();
        other_company.company_id = Uuid::new_v4();
        assert_eq!(canonical_digest(&first), canonical_digest(&first));
        assert_ne!(canonical_digest(&first), canonical_digest(&other_company));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn postgres_snapshot_is_tenant_safe_immutable_and_reports_spend_exclusions(pool: PgPool) {
        let company_a = insert_company(&pool, "a").await;
        let company_b = insert_company(&pool, "b").await;
        let base = chrono::SubsecRound::trunc_subsecs(Utc::now(), 6) - Duration::days(3)
            + Duration::nanoseconds(789);
        let (workflow_a, task_a, run_a, agent_a) =
            insert_fixture(&pool, company_a, "invoice", base).await;
        let (_workflow_b, _task_b, _run_b, _agent_b) =
            insert_fixture(&pool, company_b, "invoice", base).await;

        let spend_at = base + Duration::hours(1);
        let spend_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO spend_events(
                   company_id,task_id,company_agent_id,agent_ref,kind,amount,unit,created_at)
               VALUES($1,$2,$3,'worker','llm','1.2500','usd',$4) RETURNING id"#,
        )
        .bind(company_a)
        .bind(task_a)
        .bind(agent_a)
        .bind(spend_at)
        .fetch_one(&pool)
        .await
        .unwrap();
        let terminal_event_id: Uuid = sqlx::query_scalar(
            r#"SELECT id FROM company_workflow_economics_run_events
               WHERE company_id=$1 AND workflow_id=$2 AND run_id=$3
                 AND event_kind='terminal_success'"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(run_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        let spend_digest = canonical_spend_source_digest(
            company_a,
            spend_id,
            Some(task_a),
            Some(agent_a),
            "llm",
            "1.2500",
            "usd",
            spend_at,
        );
        sqlx::query(
            r#"INSERT INTO company_workflow_economics_spend_links(
                   company_id,run_event_id,spend_event_id,source_digest,
                   idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,$3,$4,$5,$6,$6)"#,
        )
        .bind(company_a)
        .bind(terminal_event_id)
        .bind(spend_id)
        .bind(spend_digest)
        .bind(format!("spend:{spend_id}"))
        .bind(spend_at)
        .execute(&pool)
        .await
        .unwrap();

        let request_a = EvidenceSnapshotRequest {
            company_id: company_a,
            workflow_key: "invoice".into(),
            workflow_version: "v1".into(),
            starts_at: base - Duration::hours(1),
            ends_at: base + Duration::days(1),
            as_of: base + Duration::days(2),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };
        let first = materialize_evidence_snapshot(&pool, &request_a)
            .await
            .unwrap();
        assert_eq!(first.reporting_currency, "USD");
        assert_eq!(first.evidence.successful_runs, 1);
        assert_eq!(first.evidence.spend.len(), 1);
        assert!(first
            .evidence
            .outcomes
            .iter()
            .all(|outcome| outcome.task_id == task_a && outcome.run_id == run_a));

        let late_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
               VALUES($1,$2,$3,'success',$4,$4) RETURNING id"#,
        )
        .bind(company_a)
        .bind(task_a)
        .bind(agent_a)
        .bind(base + Duration::hours(2))
        .fetch_one(&pool)
        .await
        .unwrap();
        // A backdated record observed after the as-of boundary cannot alter the
        // already materialized request or leak into a fresh as-of computation.
        sqlx::query(
            r#"INSERT INTO company_workflow_economics_run_events(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   terminal_generation,event_kind,outcome_code,source_table,
                   source_id,source_digest,idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,'v1',$3,$4,2,'attempt_started',NULL,'agent_runs',
                      $4,$5,$6,$7,$8)"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(task_a)
        .bind(late_run)
        .bind("b".repeat(64))
        .bind(format!("late:{late_run}"))
        .bind(base + Duration::hours(2))
        .bind(base + Duration::days(2) + Duration::seconds(1))
        .execute(&pool)
        .await
        .unwrap();
        let replay = materialize_evidence_snapshot(&pool, &request_a)
            .await
            .unwrap();
        assert_eq!(replay.snapshot_id, first.snapshot_id);
        assert_eq!(replay.evidence_digest, first.evidence_digest);
        assert_eq!(replay.evidence.successful_runs, 1);
        assert_eq!(replay.evidence.attempted_runs, 1);

        let request_b = EvidenceSnapshotRequest {
            company_id: company_b,
            ..request_a
        };
        let tenant_b = materialize_evidence_snapshot(&pool, &request_b)
            .await
            .unwrap();
        assert_eq!(tenant_b.evidence.successful_runs, 1);
        assert!(tenant_b.evidence.spend.is_empty());
        assert!(tenant_b
            .evidence
            .outcomes
            .iter()
            .all(|outcome| outcome.task_id != task_a && outcome.run_id != run_a));

        let cross_tenant_link = sqlx::query(
            r#"INSERT INTO company_workflow_economics_spend_links(
                   company_id,run_event_id,spend_event_id,source_digest,
                   idempotency_key,occurred_at)
               VALUES($1,$2,$3,$4,'cross-tenant',$5)"#,
        )
        .bind(company_b)
        .bind(terminal_event_id)
        .bind(spend_id)
        .bind("c".repeat(64))
        .bind(spend_at)
        .execute(&pool)
        .await;
        assert!(cross_tenant_link.is_err());
    }

    /// Capacity proof for hsm-scenario-lab-workflow-economics-6jr.10: the
    /// snapshot stays exact and responsive at a realistic event volume, and a
    /// replay of the same request is served from the persisted row instead of
    /// re-aggregating. The measured timings are printed so the bead can record
    /// the observed capacity; the asserted bounds are deliberately loose upper
    /// limits that only fail on a pathological regression.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_capacity_holds_at_realistic_event_volume(pool: PgPool) {
        let company = insert_company(&pool, "capacity").await;
        let base = Utc::now() - Duration::days(3);
        let (workflow_id, task_id, _run_id, agent_id) =
            insert_fixture(&pool, company, "capacity", base).await;

        // 2,000 additional attempted runs, each with an admitted and an
        // attempt_started event: 4,001 window events beside the fixture's
        // single settled terminal receipt.
        const EXTRA_RUNS: i64 = 2_000;
        sqlx::query(
            r#"WITH new_runs AS (
                   INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
                   SELECT $1,$2,$3,'error',$4 + make_interval(secs => g),$4 + make_interval(secs => g + 30)
                   FROM generate_series(1,$5) g
                   RETURNING id,started_at
               )
               INSERT INTO company_workflow_economics_run_events(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   terminal_generation,event_kind,outcome_code,source_table,
                   source_id,source_digest,idempotency_key,occurred_at,recorded_at)
               SELECT $1,$6,'v1',$2,new_runs.id,1,events.kind,NULL,'agent_runs',
                      new_runs.id,repeat('a',64),new_runs.id::text||':'||events.kind,
                      new_runs.started_at + make_interval(secs => events.offset_s),
                      new_runs.started_at + make_interval(secs => events.offset_s)
               FROM new_runs
               CROSS JOIN (VALUES ('admitted',0),('attempt_started',1)) AS events(kind,offset_s)"#,
        )
        .bind(company)
        .bind(task_id)
        .bind(agent_id)
        .bind(base)
        .bind(EXTRA_RUNS)
        .bind(workflow_id)
        .execute(&pool)
        .await
        .unwrap();

        let request = EvidenceSnapshotRequest {
            company_id: company,
            workflow_key: "capacity".into(),
            workflow_version: "v1".into(),
            starts_at: base - Duration::hours(1),
            ends_at: base + Duration::days(1),
            as_of: base + Duration::days(2),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };

        let build_started = std::time::Instant::now();
        let first = materialize_evidence_snapshot(&pool, &request)
            .await
            .unwrap();
        let build_elapsed = build_started.elapsed();

        // Exactness does not degrade with volume: every attempted run is
        // counted and the single settled success is not inflated.
        assert_eq!(first.evidence.attempted_runs, (EXTRA_RUNS as u64) + 1);
        assert_eq!(first.evidence.admitted_runs, (EXTRA_RUNS as u64) + 1);
        assert_eq!(first.evidence.successful_runs, 1);
        assert_eq!(first.evidence.terminal_runs, 1);
        assert_eq!(
            first.quality.outcome_source_count, 1,
            "only the settled terminal receipt is an outcome source; attempts must not inflate it"
        );

        let replay_started = std::time::Instant::now();
        let replay = materialize_evidence_snapshot(&pool, &request)
            .await
            .unwrap();
        let replay_elapsed = replay_started.elapsed();
        assert_eq!(replay.snapshot_id, first.snapshot_id);
        assert_eq!(replay.evidence_digest, first.evidence_digest);

        eprintln!(
            "capacity: {} events -> first build {} ms, cached replay {} ms",
            (2 * EXTRA_RUNS) + 3,
            build_elapsed.as_millis(),
            replay_elapsed.as_millis()
        );
        assert!(
            build_elapsed < std::time::Duration::from_secs(60),
            "snapshot build exceeded the pathological-regression bound: {build_elapsed:?}"
        );
        // The snapshot-id equality above is the real caching proof (a
        // re-aggregation would collide on the unique request digest); this
        // bound only catches a pathological regression without flaking on CI
        // I/O stalls.
        assert!(
            replay_elapsed < std::time::Duration::from_secs(5),
            "cached replay took implausibly long: {replay_elapsed:?}"
        );
    }

    /// Outcome-shaped capacity (hsm-lol item 5): a snapshot whose outcomes
    /// lineage carries hundreds of real terminal receipts must persist, pass
    /// the grounding trigger, reload from the persisted row, and re-verify
    /// its digests exactly.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_capacity_holds_with_outcome_shaped_volume(pool: PgPool) {
        let company = insert_company(&pool, "outcome-capacity").await;
        let base = chrono::SubsecRound::trunc_subsecs(Utc::now(), 6) - Duration::days(3)
            + Duration::nanoseconds(789);
        let workflow_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,'outcome_capacity','Outcome capacity') RETURNING id",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();

        const RUNS: i64 = 400;
        let seed_started = std::time::Instant::now();
        for index in 0..RUNS {
            test_support::seed_settled_workflow_run(
                &pool,
                company,
                workflow_id,
                "v1",
                100 + index,
                base + Duration::seconds(index * 10),
            )
            .await;
        }
        let seed_elapsed = seed_started.elapsed();

        let request = EvidenceSnapshotRequest {
            company_id: company,
            workflow_key: "outcome_capacity".into(),
            workflow_version: "v1".into(),
            starts_at: base - Duration::hours(1),
            ends_at: base + Duration::days(1),
            as_of: base + Duration::days(2),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };
        let build_started = std::time::Instant::now();
        let first = materialize_evidence_snapshot(&pool, &request)
            .await
            .unwrap();
        let build_elapsed = build_started.elapsed();

        assert_eq!(first.evidence.successful_runs, RUNS as u64);
        assert_eq!(first.evidence.terminal_runs, RUNS as u64);
        assert_eq!(first.evidence.outcomes.len(), RUNS as usize);
        assert!(first.has_valid_digests());

        // The reload path must return the persisted row byte-identically and
        // its recomputed digests must still verify at this lineage size.
        let reload_started = std::time::Instant::now();
        let reloaded = materialize_evidence_snapshot(&pool, &request)
            .await
            .unwrap();
        let reload_elapsed = reload_started.elapsed();
        assert_eq!(reloaded.snapshot_id, first.snapshot_id);
        assert_eq!(reloaded.evidence, first.evidence);
        assert!(reloaded.has_valid_digests());

        eprintln!(
            "outcome capacity: {RUNS} settled runs -> seed {} ms, build {} ms, reload {} ms",
            seed_elapsed.as_millis(),
            build_elapsed.as_millis(),
            reload_elapsed.as_millis()
        );
        assert!(
            build_elapsed < std::time::Duration::from_secs(60),
            "outcome-shaped build exceeded the pathological bound: {build_elapsed:?}"
        );
    }

    /// Negative proofs for the 6jr.10 database-layer guards: a fabricated
    /// snapshot is refused even when internally digest-consistent, and the
    /// runtime role can neither supply recorded_at nor future-date it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn forged_snapshots_and_backdated_recording_are_refused(pool: PgPool) {
        let company = insert_company(&pool, "forgery").await;
        let base = Utc::now() - Duration::days(3);
        let (workflow_id, task_id, run_id, agent_id) =
            insert_fixture(&pool, company, "forgery", base).await;

        // Forgery: counts inflated to 100 successes with digests recomputed to
        // be internally consistent. The grounding trigger must refuse it.
        let request = EvidenceSnapshotRequest {
            company_id: company,
            workflow_key: "forgery".into(),
            workflow_version: "v1".into(),
            starts_at: base - Duration::hours(1),
            ends_at: base + Duration::days(1),
            as_of: base + Duration::days(2),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };
        let outcomes = (0..100_u64)
            .map(|index| OutcomeLineage {
                event_id: Uuid::new_v4(),
                task_id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
                terminal_generation: 1,
                outcome: "success".into(),
                outcome_code: "settled_success".into(),
                source_table: "company_terminal_receipts".into(),
                source_id: Uuid::new_v4(),
                source_digest: format!("{:064x}", index + 1),
                occurred_at: base,
                reconciled: false,
            })
            .collect::<Vec<_>>();
        let evidence = SnapshotEvidence {
            admitted_runs: 100,
            attempted_runs: 100,
            terminal_runs: 100,
            successful_runs: 100,
            failed_runs: 0,
            cancelled_runs: 0,
            retried_runs: 0,
            recovered_runs: 0,
            reconciled_runs: 0,
            reopened_generations: 0,
            censored_runs: 0,
            outcomes,
            spend: vec![],
        };
        let quality = SnapshotQuality {
            latest_source_at: Some(base),
            outcome_source_count: 100,
            spend_source_count: 0,
            exclusions: vec![],
            unresolved_spend_count: 0,
            mixed_unit_spend_count: 0,
            source_digest_mismatch_count: 0,
        };
        let (request_digest, evidence_digest) = snapshot_digests(&request, &evidence, &quality);
        let forged = sqlx::query(
            r#"INSERT INTO company_workflow_economics_snapshots(
                   id,company_id,workflow_id,workflow_version,starts_at,ends_at,as_of,
                   cohort_key,reporting_currency,request_digest,evidence_digest,evidence,quality)
               VALUES($1,$2,$3,'v1',$4,$5,$6,'completed','USD',$7,$8,$9,$10)"#,
        )
        .bind(Uuid::new_v4())
        .bind(company)
        .bind(workflow_id)
        .bind(request.starts_at)
        .bind(request.ends_at)
        .bind(request.as_of)
        .bind(&request_digest)
        .bind(&evidence_digest)
        .bind(SqlxJson(&evidence))
        .bind(SqlxJson(&quality))
        .execute(&pool)
        .await;
        let error = format!("{:?}", forged.expect_err("forged snapshot must be refused"));
        assert!(
            error.contains("do not match the run-event ledger"),
            "unexpected refusal: {error}"
        );

        // Future-dating: recorded_at ahead of the clock is refused for every
        // role by the recorded_at guard trigger.
        let future = sqlx::query(
            r#"INSERT INTO company_workflow_economics_run_events(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   terminal_generation,event_kind,outcome_code,source_table,
                   source_id,source_digest,idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,'v1',$3,$4,1,'attempt_started',NULL,'agent_runs',
                      $4,$5,$6,$7,$8)"#,
        )
        .bind(company)
        .bind(workflow_id)
        .bind(task_id)
        .bind(run_id)
        .bind("b".repeat(64))
        .bind(format!("future:{run_id}"))
        .bind(base)
        .bind(Utc::now() + Duration::hours(1))
        .execute(&pool)
        .await;
        let error = format!(
            "{:?}",
            future.expect_err("future recorded_at must be refused")
        );
        assert!(
            error.contains("recorded_at may not be in the future"),
            "unexpected refusal: {error}"
        );

        // The runtime role cannot supply recorded_at at all: its INSERT grant
        // is column-restricted, so back-dating is a permission error.
        let mut runtime = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company)
            .execute(&mut *runtime)
            .await
            .unwrap();
        let backdated = sqlx::query(
            r#"INSERT INTO company_workflow_economics_run_events(
                   company_id,workflow_id,workflow_version,task_id,run_id,
                   terminal_generation,event_kind,outcome_code,source_table,
                   source_id,source_digest,idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,'v1',$3,$4,1,'attempt_started',NULL,'agent_runs',
                      $4,$5,$6,$7,$7)"#,
        )
        .bind(company)
        .bind(workflow_id)
        .bind(task_id)
        .bind(run_id)
        .bind("c".repeat(64))
        .bind(format!("backdate:{run_id}"))
        .bind(base)
        .execute(&mut *runtime)
        .await;
        let error = format!(
            "{:?}",
            backdated.expect_err("runtime role must not supply recorded_at")
        );
        assert!(
            error.contains("permission denied"),
            "unexpected refusal: {error}"
        );
        runtime.rollback().await.unwrap();
        let _ = agent_id;
    }
}
