//! Persistence ports for decision episodes.
//!
//! Both adapters reconstruct state through [`DecisionEpisode::replay`]. The
//! repository stores facts; it does not own or duplicate decision policy.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::decision_episode::{
    DecisionCommand, DecisionEpisode, DecisionEpisodeDocumentV1, DecisionEpisodeError,
    DecisionEpisodeSnapshot, DecisionEvent, ExpectedOutcome, OpenDecision, OutcomeObservation,
    DECISION_EPISODE_SCHEMA,
};

mod action_bindings;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionEpisodeHead {
    pub sequence: i64,
    pub event_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredDecisionEpisode {
    pub decision_key: String,
    pub document: DecisionEpisodeDocumentV1,
    pub snapshot: DecisionEpisodeSnapshot,
    pub head: DecisionEpisodeHead,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionEpisodeListItem {
    pub episode_id: Uuid,
    pub decision_key: String,
    pub dri_ref: String,
    pub opened_at: DateTime<Utc>,
    pub outcome_horizon_at: DateTime<Utc>,
}

/// Durable operator-facing request for outcome evidence.
///
/// The request itself is immutable. Its current status is derived by adapters
/// from `latest_outcome`, so late evidence appends facts instead of rewriting
/// the request that originally became due.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutcomeRequestRecord {
    pub company_id: Uuid,
    pub episode_id: Uuid,
    pub request_key: String,
    pub decision_key: String,
    pub dri_ref: String,
    pub question: String,
    pub expected_outcomes: Vec<ExpectedOutcome>,
    pub due_at: DateTime<Utc>,
    pub requested_by: String,
    pub requested_at: DateTime<Utc>,
    pub latest_outcome: Option<OutcomeObservation>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionExecutionSourceKind {
    CommandExecution,
    ToolExecution,
}

impl DecisionExecutionSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommandExecution => "command_execution",
            Self::ToolExecution => "tool_execution",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionExecutionBindingRecord {
    pub binding_id: Uuid,
    pub company_id: Uuid,
    pub episode_id: Uuid,
    pub source_kind: DecisionExecutionSourceKind,
    pub source_execution_id: Uuid,
    pub source_event_id: Option<Uuid>,
    pub source_version: Option<i64>,
    pub source_status: String,
    pub source_digest: String,
    pub bound_by: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSettlementDisposition {
    Committed,
    Failed,
    Unknown,
}

impl DecisionSettlementDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionSettlementBindingRecord {
    pub binding_id: Uuid,
    pub company_id: Uuid,
    pub episode_id: Uuid,
    pub execution_binding_id: Uuid,
    pub evidence_kind: String,
    pub source_event_id: Uuid,
    pub source_version: i64,
    pub disposition: DecisionSettlementDisposition,
    pub evidence_digest: String,
    pub bound_by: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum DecisionEpisodeStoreError {
    Domain(DecisionEpisodeError),
    InvalidDecisionKey,
    InvalidOutcomeRequest,
    InvalidBindingActor,
    IdempotencyConflict,
    HeadConflict,
    NotFound,
    ExecutionSourceNotFound,
    SettlementEvidenceUnavailable,
    Integrity { code: &'static str, sequence: i64 },
    Serialization(String),
    Persistence(sqlx::Error),
    LockPoisoned,
}

impl From<DecisionEpisodeError> for DecisionEpisodeStoreError {
    fn from(value: DecisionEpisodeError) -> Self {
        Self::Domain(value)
    }
}

impl From<sqlx::Error> for DecisionEpisodeStoreError {
    fn from(value: sqlx::Error) -> Self {
        Self::Persistence(value)
    }
}

/// The storage seam used by HTTP, schedulers, and tests.
///
/// Implementations must serialize competing appends and must not write an
/// event until the canonical domain handler accepts its command.
#[allow(async_fn_in_trait)]
pub trait DecisionEpisodeRepository: Send + Sync {
    async fn create(
        &self,
        decision_key: &str,
        open: OpenDecision,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError>;

    async fn append(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError>;

    async fn load(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError>;

    async fn list(
        &self,
        company_id: Uuid,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError>;
}

#[derive(Clone, Debug)]
struct StoredEvent {
    sequence: i64,
    kind: String,
    event: DecisionEvent,
    previous_event_hash: Option<String>,
    event_hash: String,
}

#[derive(Clone, Debug)]
struct MemoryRecord {
    decision_key: String,
    open: OpenDecision,
    open_digest: String,
    events: Vec<StoredEvent>,
}

#[derive(Default)]
struct MemoryState {
    records: BTreeMap<(Uuid, Uuid), MemoryRecord>,
    decision_keys: BTreeMap<(Uuid, String), Uuid>,
}

/// Deterministic adapter for tests, local tools, and transport contract tests.
#[derive(Clone, Default)]
pub struct InMemoryDecisionEpisodeRepository {
    state: Arc<Mutex<MemoryState>>,
}

impl DecisionEpisodeRepository for InMemoryDecisionEpisodeRepository {
    async fn create(
        &self,
        decision_key: &str,
        open: OpenDecision,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        validate_decision_key(decision_key)?;
        DecisionEpisode::open(open.clone())?;
        let open_digest = document_digest(&open)?;
        let record_key = (open.company_id, open.episode_id);
        let idempotency_key = (open.company_id, decision_key.to_owned());
        let mut state = self
            .state
            .lock()
            .map_err(|_| DecisionEpisodeStoreError::LockPoisoned)?;

        if let Some(existing_id) = state.decision_keys.get(&idempotency_key) {
            let existing = state.records.get(&(open.company_id, *existing_id)).ok_or(
                DecisionEpisodeStoreError::Integrity {
                    code: "decision_key_without_episode",
                    sequence: 0,
                },
            )?;
            if existing.open_digest != open_digest || existing.open != open {
                return Err(DecisionEpisodeStoreError::IdempotencyConflict);
            }
            return materialize(existing);
        }
        if state.records.contains_key(&record_key) {
            return Err(DecisionEpisodeStoreError::IdempotencyConflict);
        }

        state.decision_keys.insert(idempotency_key, open.episode_id);
        state.records.insert(
            record_key,
            MemoryRecord {
                decision_key: decision_key.to_owned(),
                open,
                open_digest,
                events: Vec::new(),
            },
        );
        materialize(state.records.get(&record_key).expect("inserted record"))
    }

    async fn append(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| DecisionEpisodeStoreError::LockPoisoned)?;
        let record = state
            .records
            .get_mut(&(company_id, episode_id))
            .ok_or(DecisionEpisodeStoreError::NotFound)?;
        let current = materialize(record)?;
        let (next, event) = current.document.replay()?.handle(command)?;
        let sequence = current.head.sequence + 1;
        let previous_event_hash = current.head.event_hash;
        let event_hash = event_digest(
            company_id,
            episode_id,
            sequence,
            event.kind(),
            previous_event_hash.as_deref(),
            &event,
        )?;
        record.events.push(StoredEvent {
            sequence,
            kind: event.kind().to_owned(),
            event,
            previous_event_hash,
            event_hash,
        });
        let stored = materialize(record)?;
        debug_assert_eq!(stored.snapshot, next.snapshot());
        Ok(stored)
    }

    async fn load(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        let state = self
            .state
            .lock()
            .map_err(|_| DecisionEpisodeStoreError::LockPoisoned)?;
        materialize(
            state
                .records
                .get(&(company_id, episode_id))
                .ok_or(DecisionEpisodeStoreError::NotFound)?,
        )
    }

    async fn list(
        &self,
        company_id: Uuid,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError> {
        let state = self
            .state
            .lock()
            .map_err(|_| DecisionEpisodeStoreError::LockPoisoned)?;
        let mut rows: Vec<_> = state
            .records
            .iter()
            .filter(|((record_company_id, _), _)| *record_company_id == company_id)
            .map(|(_, record)| list_item(record))
            .collect();
        rows.sort_by_key(|row| (std::cmp::Reverse(row.opened_at), row.episode_id));
        Ok(rows)
    }
}

#[derive(Clone)]
pub struct PostgresDecisionEpisodeRepository {
    pool: PgPool,
}

impl PostgresDecisionEpisodeRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn create_tx(
        tx: &mut Transaction<'_, Postgres>,
        decision_key: &str,
        open: OpenDecision,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        validate_decision_key(decision_key)?;
        DecisionEpisode::open(open.clone())?;
        set_tenant(tx, open.company_id).await?;
        let open_digest = document_digest(&open)?;
        // PostgreSQL rounds JSON timestamps to microseconds. SQLx's binary
        // timestamp encoder truncates them. Derive both indexed columns from
        // the digested document, exactly as the identity constraint does.
        let inserted = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_decision_episodes \
             (id, company_id, decision_key, task_id, goal_id, dri_ref, open_document, open_digest, outcome_horizon_at, opened_at) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8, \
                     ($7::jsonb->>'outcome_horizon_at')::timestamptz, \
                     ($7::jsonb->>'opened_at')::timestamptz) \
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(open.episode_id)
        .bind(open.company_id)
        .bind(decision_key)
        .bind(open.task_id)
        .bind(open.goal_id)
        .bind(&open.dri_ref)
        .bind(Json(open.clone()))
        .bind(&open_digest)
        .fetch_optional(&mut **tx)
        .await?;

        if inserted.is_none() {
            let existing = sqlx::query_as::<_, (Uuid, String, Json<OpenDecision>)>(
                "SELECT id, open_digest, open_document \
                 FROM company_decision_episodes \
                 WHERE company_id=$1 AND decision_key=$2 FOR UPDATE",
            )
            .bind(open.company_id)
            .bind(decision_key)
            .fetch_optional(&mut **tx)
            .await?;
            match existing {
                Some((id, digest, Json(document)))
                    if id == open.episode_id && digest == open_digest && document == open => {}
                _ => return Err(DecisionEpisodeStoreError::IdempotencyConflict),
            }
        }
        load_in_transaction(tx, open.company_id, open.episode_id, false).await
    }

    pub async fn append_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        Self::append_with_head_tx(tx, company_id, episode_id, command, None).await
    }

    pub async fn append_if_head_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
        expected_head: &DecisionEpisodeHead,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        Self::append_with_head_tx(tx, company_id, episode_id, command, Some(expected_head)).await
    }

    async fn append_with_head_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
        expected_head: Option<&DecisionEpisodeHead>,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        set_tenant(tx, company_id).await?;
        let current = load_in_transaction(tx, company_id, episode_id, true).await?;
        if expected_head.is_some_and(|head| *head != current.head) {
            return Err(DecisionEpisodeStoreError::HeadConflict);
        }
        let (_, event) = current.document.replay()?.handle(command)?;
        let sequence = current.head.sequence + 1;
        let previous_event_hash = current.head.event_hash;
        let event_hash = event_digest(
            company_id,
            episode_id,
            sequence,
            event.kind(),
            previous_event_hash.as_deref(),
            &event,
        )?;
        sqlx::query(
            "INSERT INTO company_decision_episode_events \
             (company_id, episode_id, sequence, event_kind, event_document, previous_event_hash, event_hash) \
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
        )
        .bind(company_id)
        .bind(episode_id)
        .bind(sequence)
        .bind(event.kind())
        .bind(Json(event))
        .bind(previous_event_hash)
        .bind(event_hash)
        .execute(&mut **tx)
        .await?;
        load_in_transaction(tx, company_id, episode_id, false).await
    }

    pub async fn load_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        set_tenant(tx, company_id).await?;
        load_in_transaction(tx, company_id, episode_id, false).await
    }

    pub async fn list_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError> {
        Self::list_matching_task_tx(tx, company_id, None).await
    }

    pub async fn list_for_task_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        task_id: Uuid,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError> {
        Self::list_matching_task_tx(tx, company_id, Some(task_id)).await
    }

    async fn list_matching_task_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        task_id: Option<Uuid>,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError> {
        set_tenant(tx, company_id).await?;
        let rows = sqlx::query_as::<_, (Uuid, String, String, DateTime<Utc>, DateTime<Utc>)>(
            "SELECT id, decision_key, dri_ref, opened_at, outcome_horizon_at \
             FROM company_decision_episodes WHERE company_id=$1 \
             AND ($2::uuid IS NULL OR task_id=$2) \
             ORDER BY opened_at DESC, id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(episode_id, decision_key, dri_ref, opened_at, outcome_horizon_at)| {
                    DecisionEpisodeListItem {
                        episode_id,
                        decision_key,
                        dri_ref,
                        opened_at,
                        outcome_horizon_at,
                    }
                },
            )
            .collect())
    }

    /// Materialize due evidence requests without manufacturing an outcome.
    ///
    /// Only resolved episodes whose declared horizon has arrived qualify.
    /// A mature or censored observation is terminal for request creation;
    /// preliminary and unknown observations remain eligible for later proof.
    pub async fn materialize_due_outcome_requests_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        as_of: DateTime<Utc>,
        requested_by: &str,
        limit: u16,
    ) -> Result<Vec<DecisionOutcomeRequestRecord>, DecisionEpisodeStoreError> {
        validate_outcome_request(requested_by, limit)?;
        set_tenant(tx, company_id).await?;
        let rows = sqlx::query_as::<_, OutcomeRequestRow>(
            r#"WITH candidates AS (
                   SELECT episode.company_id, episode.id AS episode_id,
                          'decision-outcome:' || episode.id::text AS request_key,
                          episode.outcome_horizon_at AS due_at
                     FROM company_decision_episodes episode
                    WHERE episode.company_id=$1
                      AND episode.outcome_horizon_at <= $2::text::timestamptz
                      AND EXISTS (
                          SELECT 1
                            FROM company_decision_episode_events resolved
                           WHERE resolved.company_id=episode.company_id
                             AND resolved.episode_id=episode.id
                             AND resolved.event_kind='decision_resolved'
                      )
                      AND NOT EXISTS (
                          SELECT 1
                            FROM company_decision_episode_events observed
                           WHERE observed.company_id=episode.company_id
                             AND observed.episode_id=episode.id
                             AND observed.event_kind='outcome_observed'
                             AND observed.event_document #>> '{body,status}'
                                 IN ('mature','censored')
                      )
                    ORDER BY episode.outcome_horizon_at, episode.id
                    LIMIT $4
               ), inserted AS (
                   INSERT INTO company_decision_outcome_requests
                       (company_id, episode_id, request_key, due_at,
                        requested_by, requested_at)
                   SELECT company_id, episode_id, request_key, due_at, $3, $2::text::timestamptz
                     FROM candidates
                   ON CONFLICT (company_id, episode_id) DO NOTHING
                   RETURNING company_id, episode_id, request_key, due_at,
                             requested_by, requested_at
               )
               SELECT inserted.company_id, inserted.episode_id,
                      inserted.request_key, inserted.due_at,
                      inserted.requested_by, inserted.requested_at
                 FROM inserted
                ORDER BY inserted.due_at, inserted.episode_id"#,
        )
        .bind(company_id)
        .bind(as_of.to_rfc3339())
        .bind(requested_by)
        .bind(i64::from(limit))
        .fetch_all(&mut **tx)
        .await?;
        materialize_outcome_requests(tx, rows).await
    }

    pub async fn list_outcome_requests_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        limit: u16,
    ) -> Result<Vec<DecisionOutcomeRequestRecord>, DecisionEpisodeStoreError> {
        validate_outcome_request("reader", limit)?;
        set_tenant(tx, company_id).await?;
        let rows = sqlx::query_as::<_, OutcomeRequestRow>(
            r#"SELECT request.company_id, request.episode_id,
                      request.request_key, request.due_at,
                      request.requested_by, request.requested_at
                 FROM company_decision_outcome_requests request
                WHERE request.company_id=$1
                ORDER BY request.due_at, request.episode_id
                LIMIT $2"#,
        )
        .bind(company_id)
        .bind(i64::from(limit))
        .fetch_all(&mut **tx)
        .await?;
        materialize_outcome_requests(tx, rows).await
    }

    pub async fn load_outcome_request_tx(
        tx: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<Option<DecisionOutcomeRequestRecord>, DecisionEpisodeStoreError> {
        set_tenant(tx, company_id).await?;
        let row = sqlx::query_as::<_, OutcomeRequestRow>(
            r#"SELECT request.company_id, request.episode_id,
                      request.request_key, request.due_at,
                      request.requested_by, request.requested_at
                 FROM company_decision_outcome_requests request
                WHERE request.company_id=$1 AND request.episode_id=$2"#,
        )
        .bind(company_id)
        .bind(episode_id)
        .fetch_optional(&mut **tx)
        .await?;
        match row {
            Some(row) => Ok(Some(materialize_outcome_request(tx, row).await?)),
            None => Ok(None),
        }
    }
}

type OutcomeRequestRow = (Uuid, Uuid, String, DateTime<Utc>, String, DateTime<Utc>);

async fn materialize_outcome_requests(
    tx: &mut Transaction<'_, Postgres>,
    rows: Vec<OutcomeRequestRow>,
) -> Result<Vec<DecisionOutcomeRequestRecord>, DecisionEpisodeStoreError> {
    let mut requests = Vec::with_capacity(rows.len());
    for row in rows {
        requests.push(materialize_outcome_request(tx, row).await?);
    }
    Ok(requests)
}

async fn materialize_outcome_request(
    tx: &mut Transaction<'_, Postgres>,
    row: OutcomeRequestRow,
) -> Result<DecisionOutcomeRequestRecord, DecisionEpisodeStoreError> {
    let (company_id, episode_id, request_key, due_at, requested_by, requested_at) = row;
    let stored = load_in_transaction(tx, company_id, episode_id, false).await?;
    let open = &stored.document.open;
    // A sub-microsecond document still has to match the exact PostgreSQL
    // representation of its horizon. Never accept a tolerance window.
    if open.outcome_horizon_at != due_at
        && !sqlx::query_scalar::<_, bool>("SELECT $1::text::timestamptz = $2")
            .bind(open.outcome_horizon_at.to_rfc3339())
            .bind(due_at)
            .fetch_one(&mut **tx)
            .await?
    {
        return Err(DecisionEpisodeStoreError::Integrity {
            code: "outcome_request_root_mismatch",
            sequence: 0,
        });
    }
    let latest_outcome = stored
        .document
        .events
        .iter()
        .rev()
        .find_map(|event| match event {
            DecisionEvent::OutcomeObserved(outcome) => Some(outcome.clone()),
            _ => None,
        });
    Ok(DecisionOutcomeRequestRecord {
        company_id,
        episode_id,
        request_key,
        decision_key: stored.decision_key,
        dri_ref: open.dri_ref.clone(),
        question: open.question.clone(),
        expected_outcomes: open.expected_outcomes.clone(),
        due_at,
        requested_by,
        requested_at,
        latest_outcome,
    })
}

impl DecisionEpisodeRepository for PostgresDecisionEpisodeRepository {
    async fn create(
        &self,
        decision_key: &str,
        open: OpenDecision,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        let mut tx = self.pool.begin().await?;
        let stored = Self::create_tx(&mut tx, decision_key, open).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn append(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
        command: DecisionCommand,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        let mut tx = self.pool.begin().await?;
        let stored = Self::append_tx(&mut tx, company_id, episode_id, command).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn load(
        &self,
        company_id: Uuid,
        episode_id: Uuid,
    ) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
        let mut tx = self.pool.begin().await?;
        let stored = Self::load_tx(&mut tx, company_id, episode_id).await?;
        tx.commit().await?;
        Ok(stored)
    }

    async fn list(
        &self,
        company_id: Uuid,
    ) -> Result<Vec<DecisionEpisodeListItem>, DecisionEpisodeStoreError> {
        let mut tx = self.pool.begin().await?;
        let rows = Self::list_tx(&mut tx, company_id).await?;
        tx.commit().await?;
        Ok(rows)
    }
}

async fn set_tenant(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn load_in_transaction(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    lock_root: bool,
) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
    if lock_root {
        // Decision roots are immutable, and the runtime role deliberately has
        // no UPDATE authority on them. A row-level `FOR UPDATE` lock therefore
        // cannot be acquired by the production principal. Serialize appends
        // with a transaction-scoped lock keyed to the tenant and episode
        // instead; every append takes this before reading the current head.
        sqlx::query(
            "SELECT pg_advisory_xact_lock(\
                 hashtextextended($1::text || ':' || $2::text, 392732887109)\
             )",
        )
        .bind(company_id)
        .bind(episode_id)
        .execute(&mut **tx)
        .await?;
    }
    let root_sql = "SELECT decision_key, open_digest, open_document \
         FROM company_decision_episodes WHERE company_id=$1 AND id=$2";
    let (decision_key, open_digest, Json(open)) =
        sqlx::query_as::<_, (String, String, Json<OpenDecision>)>(root_sql)
            .bind(company_id)
            .bind(episode_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(DecisionEpisodeStoreError::NotFound)?;
    let rows = sqlx::query_as::<_, (i64, String, Json<DecisionEvent>, Option<String>, String)>(
        "SELECT sequence, event_kind, event_document, previous_event_hash, event_hash \
         FROM company_decision_episode_events \
         WHERE company_id=$1 AND episode_id=$2 ORDER BY sequence",
    )
    .bind(company_id)
    .bind(episode_id)
    .fetch_all(&mut **tx)
    .await?;
    let record = MemoryRecord {
        decision_key,
        open,
        open_digest,
        events: rows
            .into_iter()
            .map(
                |(sequence, kind, Json(event), previous_event_hash, event_hash)| StoredEvent {
                    sequence,
                    kind,
                    event,
                    previous_event_hash,
                    event_hash,
                },
            )
            .collect(),
    };
    materialize(&record)
}

fn materialize(record: &MemoryRecord) -> Result<StoredDecisionEpisode, DecisionEpisodeStoreError> {
    if document_digest(&record.open)? != record.open_digest {
        return Err(DecisionEpisodeStoreError::Integrity {
            code: "open_digest_mismatch",
            sequence: 0,
        });
    }
    let mut expected_previous: Option<String> = None;
    let mut events = Vec::with_capacity(record.events.len());
    for (index, stored) in record.events.iter().enumerate() {
        let expected_sequence = index as i64 + 1;
        if stored.sequence != expected_sequence {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "non_contiguous_sequence",
                sequence: stored.sequence,
            });
        }
        if stored.kind != stored.event.kind() {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "event_kind_mismatch",
                sequence: stored.sequence,
            });
        }
        if stored.previous_event_hash != expected_previous {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "previous_hash_mismatch",
                sequence: stored.sequence,
            });
        }
        let expected_hash = event_digest(
            record.open.company_id,
            record.open.episode_id,
            stored.sequence,
            &stored.kind,
            stored.previous_event_hash.as_deref(),
            &stored.event,
        )?;
        if stored.event_hash != expected_hash {
            return Err(DecisionEpisodeStoreError::Integrity {
                code: "event_hash_mismatch",
                sequence: stored.sequence,
            });
        }
        expected_previous = Some(stored.event_hash.clone());
        events.push(stored.event.clone());
    }
    let document = DecisionEpisodeDocumentV1 {
        schema: DECISION_EPISODE_SCHEMA.to_owned(),
        open: record.open.clone(),
        events,
    };
    let snapshot = document.replay()?.snapshot();
    Ok(StoredDecisionEpisode {
        decision_key: record.decision_key.clone(),
        document,
        snapshot,
        head: DecisionEpisodeHead {
            sequence: record.events.len() as i64,
            event_hash: expected_previous,
        },
    })
}

fn list_item(record: &MemoryRecord) -> DecisionEpisodeListItem {
    DecisionEpisodeListItem {
        episode_id: record.open.episode_id,
        decision_key: record.decision_key.clone(),
        dri_ref: record.open.dri_ref.clone(),
        opened_at: record.open.opened_at,
        outcome_horizon_at: record.open.outcome_horizon_at,
    }
}

fn validate_decision_key(decision_key: &str) -> Result<(), DecisionEpisodeStoreError> {
    if decision_key.trim().is_empty() || decision_key.len() > 200 {
        return Err(DecisionEpisodeStoreError::InvalidDecisionKey);
    }
    Ok(())
}

fn validate_outcome_request(
    requested_by: &str,
    limit: u16,
) -> Result<(), DecisionEpisodeStoreError> {
    if requested_by.trim().is_empty() || limit == 0 || limit > 500 {
        return Err(DecisionEpisodeStoreError::InvalidOutcomeRequest);
    }
    Ok(())
}

fn document_digest(value: &impl Serialize) -> Result<String, DecisionEpisodeStoreError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| DecisionEpisodeStoreError::Serialization(error.to_string()))?;
    Ok(sha256(&bytes))
}

fn event_digest(
    company_id: Uuid,
    episode_id: Uuid,
    sequence: i64,
    kind: &str,
    previous_event_hash: Option<&str>,
    event: &DecisionEvent,
) -> Result<String, DecisionEpisodeStoreError> {
    #[derive(Serialize)]
    struct HashEnvelope<'a> {
        company_id: Uuid,
        episode_id: Uuid,
        sequence: i64,
        event_kind: &'a str,
        previous_event_hash: Option<&'a str>,
        event: &'a DecisionEvent,
    }
    document_digest(&HashEnvelope {
        company_id,
        episode_id,
        sequence,
        event_kind: kind,
        previous_event_hash,
        event,
    })
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(71);
    encoded.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write;
        write!(&mut encoded, "{byte:02x}").expect("writing to a string cannot fail");
    }
    encoded
}
