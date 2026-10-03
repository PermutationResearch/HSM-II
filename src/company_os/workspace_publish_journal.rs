//! Durable reconciliation journal for an executable plan's multi-file work.
//!
//! A `journaled` workspace plan still publishes one file at a time.  This
//! module records the *transaction-shaped* facts needed to recover honestly:
//! intent, each settled workspace receipt, suspensions, and the terminal
//! disposition.  It never calls a collection of files atomic and it never
//! attempts a best-effort rollback behind the caller's back.

use std::collections::BTreeMap;

use hsm_api_contract::{WorkspaceEffectKind, canonical_input_digest, validate_workspace_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    execution_log::{self, EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT, ExecutionEventRow},
    workspace_effect::{WorkspaceEffectReceipt, WorkspaceEffectStatus},
};

pub const WORKSPACE_PUBLISH_JOURNAL_IDENTITY_SCHEMA_V1: &str =
    "hsm.company_os.workspace_publish_journal_identity.v1";
pub const WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1: &str =
    "hsm.company_os.workspace_publish_journal_event.v1";

/// The stable identity of one named workspace transaction.  A scheduler retry
/// uses the same plan/input/task/journal key, even if an operator tries to
/// start it through another transport.  `run_id` is deliberately *not* part
/// of this identity: a new run must not silently restart a partly-published
/// named transaction.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacePublishJournalIdentityV1 {
    pub schema: String,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub plan_digest: String,
    pub input_digest: String,
    pub journal_key: String,
    pub journal_id: String,
}

impl WorkspacePublishJournalIdentityV1 {
    pub fn new(
        company_id: Uuid,
        task_id: Uuid,
        plan_digest: impl Into<String>,
        input_digest: impl Into<String>,
        journal_key: impl Into<String>,
    ) -> Result<Self, String> {
        let mut identity = Self {
            schema: WORKSPACE_PUBLISH_JOURNAL_IDENTITY_SCHEMA_V1.into(),
            company_id,
            task_id,
            plan_digest: plan_digest.into(),
            input_digest: input_digest.into(),
            journal_key: journal_key.into(),
            journal_id: String::new(),
        };
        identity.journal_id = identity.canonical_digest()?;
        identity.validate()?;
        Ok(identity)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != WORKSPACE_PUBLISH_JOURNAL_IDENTITY_SCHEMA_V1 {
            return Err("unsupported workspace publish journal identity schema".into());
        }
        if self.company_id.is_nil() || self.task_id.is_nil() {
            return Err("workspace publish journal company and task ids must be non-nil".into());
        }
        validate_digest("plan_digest", &self.plan_digest)?;
        validate_digest("input_digest", &self.input_digest)?;
        validate_identifier("journal_key", &self.journal_key)?;
        let expected = self.canonical_digest()?;
        if self.journal_id != expected {
            return Err(format!(
                "workspace publish journal identity digest mismatch; expected {expected}"
            ));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Value::Object(object) = &mut value {
            object.remove("journalId");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePublishJournalPhase {
    Begun,
    EffectSettled,
    Suspended,
    Terminal,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePublishJournalTerminalStatus {
    Succeeded,
    Failed,
    ReconciliationRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspacePublishJournalStatus {
    Open,
    Suspended,
    Succeeded,
    Failed,
    ReconciliationRequired,
}

impl WorkspacePublishJournalStatus {
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::ReconciliationRequired
        )
    }
}

/// One hash-chained task-event payload in the workspace publication journal.
/// The task-event sequence orders events in the ledger; `previous_event_digest`
/// makes the journal itself portable and independently verifiable.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacePublishJournalEventV1 {
    pub schema: String,
    pub identity: WorkspacePublishJournalIdentityV1,
    pub phase: WorkspacePublishJournalPhase,
    pub run_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<WorkspaceEffectKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_write_set: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_status: Option<WorkspaceEffectStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_event_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_event_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension_checkpoint_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_status: Option<WorkspacePublishJournalTerminalStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_event_digest: Option<String>,
    pub event_digest: String,
}

impl WorkspacePublishJournalEventV1 {
    pub fn seal(mut self) -> Result<Self, String> {
        self.declared_write_set.sort();
        self.declared_write_set.dedup();
        self.event_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1 {
            return Err("unsupported workspace publish journal event schema".into());
        }
        self.identity.validate()?;
        if self.run_id.is_nil() {
            return Err("workspace publish journal run id must be non-nil".into());
        }
        for path in &self.declared_write_set {
            validate_workspace_path(path).map_err(|error| {
                format!("workspace publish journal write-set path is invalid: {error}")
            })?;
        }
        let expected = self.canonical_digest()?;
        if self.event_digest != expected {
            return Err(format!(
                "workspace publish journal event digest mismatch; expected {expected}"
            ));
        }

        let effect_fields_present = self.invocation_key.is_some()
            || self.effect_id.is_some()
            || self.operation.is_some()
            || !self.declared_write_set.is_empty()
            || self.workspace_status.is_some()
            || self.request_digest.is_some()
            || self.receipt_digest.is_some()
            || self.receipt_event_id.is_some()
            || self.evidence_id.is_some()
            || self.result_event_id.is_some();
        match self.phase {
            WorkspacePublishJournalPhase::Begun => {
                if self.previous_event_digest.is_some()
                    || effect_fields_present
                    || self.suspension_checkpoint_digest.is_some()
                    || self.terminal_status.is_some()
                {
                    return Err(
                        "workspace publish journal begin has unexpected lifecycle data".into(),
                    );
                }
            }
            WorkspacePublishJournalPhase::EffectSettled => {
                validate_previous_digest(self.previous_event_digest.as_deref())?;
                validate_nonempty("invocation_key", self.invocation_key.as_deref())?;
                if self.effect_id.is_none_or(|effect_id| effect_id.is_nil())
                    || self.operation.is_none()
                    || self.workspace_status.is_none()
                    || self.request_digest.is_none()
                    || self.receipt_digest.is_none()
                    || self
                        .evidence_id
                        .is_none_or(|evidence_id| evidence_id.is_nil())
                    || self
                        .result_event_id
                        .is_none_or(|result_event_id| result_event_id.is_nil())
                {
                    return Err(
                        "workspace publish journal effect is missing a settled identity".into(),
                    );
                }
                validate_optional_digest("request_digest", self.request_digest.as_deref())?;
                validate_optional_digest("receipt_digest", self.receipt_digest.as_deref())?;
                if self.suspension_checkpoint_digest.is_some() || self.terminal_status.is_some() {
                    return Err(
                        "workspace publish journal effect has incompatible lifecycle data".into(),
                    );
                }
            }
            WorkspacePublishJournalPhase::Suspended => {
                validate_previous_digest(self.previous_event_digest.as_deref())?;
                validate_optional_digest(
                    "suspension_checkpoint_digest",
                    self.suspension_checkpoint_digest.as_deref(),
                )?;
                if self.suspension_checkpoint_digest.is_none()
                    || effect_fields_present
                    || self.terminal_status.is_some()
                {
                    return Err("workspace publish journal suspension is malformed".into());
                }
            }
            WorkspacePublishJournalPhase::Terminal => {
                validate_previous_digest(self.previous_event_digest.as_deref())?;
                if self.terminal_status.is_none()
                    || effect_fields_present
                    || self.suspension_checkpoint_digest.is_some()
                {
                    return Err("workspace publish journal terminal is malformed".into());
                }
            }
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Value::Object(object) = &mut value {
            object.remove("eventDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspacePublishJournalEffect {
    pub invocation_key: String,
    pub effect_id: Uuid,
    pub operation: WorkspaceEffectKind,
    pub declared_write_set: Vec<String>,
    pub workspace_status: WorkspaceEffectStatus,
    pub request_digest: String,
    pub receipt_digest: String,
    pub receipt_event_id: Option<Uuid>,
    pub evidence_id: Uuid,
    pub result_event_id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspacePublishJournalProjection {
    pub identity: WorkspacePublishJournalIdentityV1,
    pub run_id: Uuid,
    pub status: WorkspacePublishJournalStatus,
    pub settled_effects: BTreeMap<String, WorkspacePublishJournalEffect>,
    pub last_event_id: Uuid,
    pub last_event_digest: String,
}

impl WorkspacePublishJournalProjection {
    #[must_use]
    pub fn published_write_count(&self) -> usize {
        self.settled_effects
            .values()
            .filter(|effect| {
                effect.workspace_status == WorkspaceEffectStatus::Published
                    && !effect.declared_write_set.is_empty()
            })
            .count()
    }

    #[must_use]
    pub fn needs_reconciliation(&self) -> bool {
        self.status == WorkspacePublishJournalStatus::ReconciliationRequired
    }
}

/// Create the intent record if it is absent, otherwise recover the existing
/// active journal.  A journal is named independently of its run, so another
/// run cannot reuse a partly-settled transaction as if it were fresh work.
pub async fn ensure_workspace_publish_journal(
    pool: &PgPool,
    identity: &WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
    actor: &str,
) -> Result<WorkspacePublishJournalProjection, String> {
    identity.validate()?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("workspace publish journal transaction: {error}"))?;
    lock_workspace_publish_journal_tx(&mut tx, identity).await?;
    let projection = match load_workspace_publish_journal_tx(&mut tx, identity).await? {
        Some(projection) => {
            require_active_run(&projection, run_id)?;
            projection
        }
        None => {
            let event = began_event(identity.clone(), run_id).seal()?;
            let row = append_event_tx(&mut tx, identity, actor, &event).await?;
            replay_workspace_publish_journal(identity, [(row.id, event)])?
                .ok_or_else(|| "workspace publish journal begin was not replayable".to_owned())?
        }
    };
    tx.commit()
        .await
        .map_err(|error| format!("workspace publish journal commit: {error}"))?;
    Ok(projection)
}

/// Acquire the journal lock before appending any other task events in the
/// transaction.  This keeps the lock order consistent with journal creation:
/// journal lock first, then the task sequence lock in `append_tx`.
pub async fn lock_workspace_publish_journal_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
) -> Result<(), String> {
    identity.validate()?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 97))")
        .bind(&identity.journal_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| format!("workspace publish journal lock: {error}"))?;
    Ok(())
}

/// Append the receipt linkage for one settled workspace effect.  Callers must
/// hold [`lock_workspace_publish_journal_tx`] on `tx` before any task-event
/// append, so concurrent scheduler attempts cannot interleave an apparently
/// valid journal chain.
pub async fn append_workspace_effect_settled_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
    actor: &str,
    invocation_key: &str,
    receipt: &WorkspaceEffectReceipt,
    evidence_id: Uuid,
    result_event_id: Uuid,
) -> Result<ExecutionEventRow, String> {
    let projection = require_active_projection_tx(tx, identity, run_id).await?;
    if invocation_key.trim().is_empty() {
        return Err("workspace publish journal invocation key is required".into());
    }
    if projection.settled_effects.contains_key(invocation_key) {
        return Err(format!(
            "workspace publish journal already has a receipt for invocation {invocation_key:?}"
        ));
    }
    if receipt.authority.company_id != identity.company_id
        || receipt.authority.task_id != identity.task_id
        || receipt.authority.run_id != Some(run_id)
    {
        return Err("workspace receipt authority does not bind this journal run".into());
    }
    if receipt.effect_id.is_nil() || evidence_id.is_nil() || result_event_id.is_nil() {
        return Err("workspace publish journal effect identities must be non-nil".into());
    }
    validate_digest("workspace receipt request_digest", &receipt.request_digest)?;
    validate_digest("workspace receipt receipt_digest", &receipt.receipt_digest)?;
    let event = WorkspacePublishJournalEventV1 {
        schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
        identity: identity.clone(),
        phase: WorkspacePublishJournalPhase::EffectSettled,
        run_id,
        invocation_key: Some(invocation_key.into()),
        effect_id: Some(receipt.effect_id),
        operation: Some(receipt.operation),
        declared_write_set: receipt.declared_write_set.clone(),
        workspace_status: Some(receipt.status),
        request_digest: Some(receipt.request_digest.clone()),
        receipt_digest: Some(receipt.receipt_digest.clone()),
        receipt_event_id: receipt.receipt_event_id,
        evidence_id: Some(evidence_id),
        result_event_id: Some(result_event_id),
        suspension_checkpoint_digest: None,
        terminal_status: None,
        previous_event_digest: Some(projection.last_event_digest),
        event_digest: String::new(),
    }
    .seal()?;
    append_event_tx(tx, identity, actor, &event).await
}

/// Record a human gate without pretending it commits or rolls back any prior
/// per-file publication.
pub async fn append_workspace_publish_suspension_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
    actor: &str,
    checkpoint_digest: &str,
) -> Result<ExecutionEventRow, String> {
    validate_digest(
        "workspace publish journal checkpoint_digest",
        checkpoint_digest,
    )?;
    let projection = require_active_projection_tx(tx, identity, run_id).await?;
    let event = WorkspacePublishJournalEventV1 {
        schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
        identity: identity.clone(),
        phase: WorkspacePublishJournalPhase::Suspended,
        run_id,
        invocation_key: None,
        effect_id: None,
        operation: None,
        declared_write_set: Vec::new(),
        workspace_status: None,
        request_digest: None,
        receipt_digest: None,
        receipt_event_id: None,
        evidence_id: None,
        result_event_id: None,
        suspension_checkpoint_digest: Some(checkpoint_digest.into()),
        terminal_status: None,
        previous_event_digest: Some(projection.last_event_digest),
        event_digest: String::new(),
    }
    .seal()?;
    append_event_tx(tx, identity, actor, &event).await
}

/// Close the named transaction.  A plan-level failure becomes
/// `reconciliation_required` when at least one mutation was already
/// published.  This is a recovery instruction, not a claim that the runtime
/// can atomically undo those files.
pub async fn append_workspace_publish_terminal_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
    actor: &str,
    requested_status: WorkspacePublishJournalTerminalStatus,
) -> Result<ExecutionEventRow, String> {
    let projection = require_active_projection_tx(tx, identity, run_id).await?;
    let terminal_status = match requested_status {
        WorkspacePublishJournalTerminalStatus::Failed if projection.published_write_count() > 0 => {
            WorkspacePublishJournalTerminalStatus::ReconciliationRequired
        }
        other => other,
    };
    let event = WorkspacePublishJournalEventV1 {
        schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
        identity: identity.clone(),
        phase: WorkspacePublishJournalPhase::Terminal,
        run_id,
        invocation_key: None,
        effect_id: None,
        operation: None,
        declared_write_set: Vec::new(),
        workspace_status: None,
        request_digest: None,
        receipt_digest: None,
        receipt_event_id: None,
        evidence_id: None,
        result_event_id: None,
        suspension_checkpoint_digest: None,
        terminal_status: Some(terminal_status),
        previous_event_digest: Some(projection.last_event_digest),
        event_digest: String::new(),
    }
    .seal()?;
    append_event_tx(tx, identity, actor, &event).await
}

pub async fn load_workspace_publish_journal(
    pool: &PgPool,
    identity: &WorkspacePublishJournalIdentityV1,
) -> Result<Option<WorkspacePublishJournalProjection>, String> {
    identity.validate()?;
    let rows = journal_rows(pool, identity).await?;
    replay_rows(identity, rows)
}

fn began_event(
    identity: WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
) -> WorkspacePublishJournalEventV1 {
    WorkspacePublishJournalEventV1 {
        schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
        identity,
        phase: WorkspacePublishJournalPhase::Begun,
        run_id,
        invocation_key: None,
        effect_id: None,
        operation: None,
        declared_write_set: Vec::new(),
        workspace_status: None,
        request_digest: None,
        receipt_digest: None,
        receipt_event_id: None,
        evidence_id: None,
        result_event_id: None,
        suspension_checkpoint_digest: None,
        terminal_status: None,
        previous_event_digest: None,
        event_digest: String::new(),
    }
}

async fn require_active_projection_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
    run_id: Uuid,
) -> Result<WorkspacePublishJournalProjection, String> {
    let projection = load_workspace_publish_journal_tx(tx, identity)
        .await?
        .ok_or_else(|| "workspace publish journal intent is missing".to_owned())?;
    require_active_run(&projection, run_id)?;
    Ok(projection)
}

fn require_active_run(
    projection: &WorkspacePublishJournalProjection,
    run_id: Uuid,
) -> Result<(), String> {
    if projection.run_id != run_id {
        return Err(
            "workspace publish journal belongs to another run; reconciliation is required before reuse"
                .into(),
        );
    }
    if projection.status.is_terminal() {
        return Err(
            "workspace publish journal is terminal; do not reopen it as a fresh execution".into(),
        );
    }
    Ok(())
}

async fn append_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
    actor: &str,
    event: &WorkspacePublishJournalEventV1,
) -> Result<ExecutionEventRow, String> {
    event.validate()?;
    if event.identity != *identity {
        return Err(
            "workspace publish journal event identity does not match its ledger stream".into(),
        );
    }
    execution_log::append_tx(
        tx,
        identity.task_id,
        identity.company_id,
        EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT,
        actor,
        serde_json::to_value(event)
            .map_err(|error| format!("workspace publish journal serialization: {error}"))?,
    )
    .await
    .map_err(|error| format!("workspace publish journal append: {error}"))
}

async fn journal_rows(
    pool: &PgPool,
    identity: &WorkspacePublishJournalIdentityV1,
) -> Result<Vec<ExecutionEventRow>, String> {
    sqlx::query_as::<_, ExecutionEventRow>(
        "SELECT id, seq, event_type, actor, payload, created_at
         FROM task_events
         WHERE task_id=$1 AND company_id=$2 AND event_type=$3
           AND payload->'identity'->>'journalId'=$4
         ORDER BY seq ASC",
    )
    .bind(identity.task_id)
    .bind(identity.company_id)
    .bind(EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT)
    .bind(&identity.journal_id)
    .fetch_all(pool)
    .await
    .map_err(|error| format!("workspace publish journal lookup: {error}"))
}

async fn load_workspace_publish_journal_tx(
    tx: &mut Transaction<'_, Postgres>,
    identity: &WorkspacePublishJournalIdentityV1,
) -> Result<Option<WorkspacePublishJournalProjection>, String> {
    let rows = sqlx::query_as::<_, ExecutionEventRow>(
        "SELECT id, seq, event_type, actor, payload, created_at
         FROM task_events
         WHERE task_id=$1 AND company_id=$2 AND event_type=$3
           AND payload->'identity'->>'journalId'=$4
         ORDER BY seq ASC",
    )
    .bind(identity.task_id)
    .bind(identity.company_id)
    .bind(EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT)
    .bind(&identity.journal_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| format!("workspace publish journal lookup: {error}"))?;
    replay_rows(identity, rows)
}

fn replay_rows(
    identity: &WorkspacePublishJournalIdentityV1,
    rows: Vec<ExecutionEventRow>,
) -> Result<Option<WorkspacePublishJournalProjection>, String> {
    let events = rows
        .into_iter()
        .map(|row| {
            let event = serde_json::from_value::<WorkspacePublishJournalEventV1>(row.payload.0)
                .map_err(|error| format!("workspace publish journal payload: {error}"))?;
            Ok((row.id, event))
        })
        .collect::<Result<Vec<_>, String>>()?;
    replay_workspace_publish_journal(identity, events)
}

pub fn replay_workspace_publish_journal(
    identity: &WorkspacePublishJournalIdentityV1,
    events: impl IntoIterator<Item = (Uuid, WorkspacePublishJournalEventV1)>,
) -> Result<Option<WorkspacePublishJournalProjection>, String> {
    identity.validate()?;
    let mut projection = None;
    for (event_id, event) in events {
        event.validate()?;
        if event_id.is_nil() {
            return Err("workspace publish journal task event id must be non-nil".into());
        }
        if event.identity != *identity {
            return Err("workspace publish journal stream mixes identities".into());
        }
        match projection.as_mut() {
            None => {
                if event.phase != WorkspacePublishJournalPhase::Begun {
                    return Err("workspace publish journal must begin with an intent event".into());
                }
                projection = Some(WorkspacePublishJournalProjection {
                    identity: identity.clone(),
                    run_id: event.run_id,
                    status: WorkspacePublishJournalStatus::Open,
                    settled_effects: BTreeMap::new(),
                    last_event_id: event_id,
                    last_event_digest: event.event_digest,
                });
            }
            Some(projection) => apply_event(projection, event_id, event)?,
        }
    }
    Ok(projection)
}

fn apply_event(
    projection: &mut WorkspacePublishJournalProjection,
    event_id: Uuid,
    event: WorkspacePublishJournalEventV1,
) -> Result<(), String> {
    if projection.status.is_terminal() {
        return Err("workspace publish journal has events after its terminal disposition".into());
    }
    if event.run_id != projection.run_id {
        return Err("workspace publish journal stream mixes run identities".into());
    }
    if event.previous_event_digest.as_deref() != Some(projection.last_event_digest.as_str()) {
        return Err("workspace publish journal previous-event digest does not match".into());
    }
    match event.phase {
        WorkspacePublishJournalPhase::Begun => {
            return Err("workspace publish journal may contain only one intent event".into());
        }
        WorkspacePublishJournalPhase::EffectSettled => {
            let invocation_key = event.invocation_key.clone().ok_or_else(|| {
                "workspace publish journal effect invocation is missing".to_owned()
            })?;
            if projection.settled_effects.contains_key(&invocation_key) {
                return Err(format!(
                    "workspace publish journal has duplicate invocation {invocation_key:?}"
                ));
            }
            projection.settled_effects.insert(
                invocation_key.clone(),
                WorkspacePublishJournalEffect {
                    invocation_key,
                    effect_id: event.effect_id.expect("validated effect id"),
                    operation: event.operation.expect("validated operation"),
                    declared_write_set: event.declared_write_set,
                    workspace_status: event.workspace_status.expect("validated workspace status"),
                    request_digest: event.request_digest.expect("validated request digest"),
                    receipt_digest: event.receipt_digest.expect("validated receipt digest"),
                    receipt_event_id: event.receipt_event_id,
                    evidence_id: event.evidence_id.expect("validated evidence id"),
                    result_event_id: event.result_event_id.expect("validated result event id"),
                },
            );
            projection.status = WorkspacePublishJournalStatus::Open;
        }
        WorkspacePublishJournalPhase::Suspended => {
            projection.status = WorkspacePublishJournalStatus::Suspended;
        }
        WorkspacePublishJournalPhase::Terminal => {
            projection.status = match event.terminal_status.expect("validated terminal status") {
                WorkspacePublishJournalTerminalStatus::Succeeded => {
                    WorkspacePublishJournalStatus::Succeeded
                }
                WorkspacePublishJournalTerminalStatus::Failed => {
                    WorkspacePublishJournalStatus::Failed
                }
                WorkspacePublishJournalTerminalStatus::ReconciliationRequired => {
                    WorkspacePublishJournalStatus::ReconciliationRequired
                }
            };
        }
    }
    projection.last_event_id = event_id;
    projection.last_event_digest = event.event_digest;
    Ok(())
}

fn validate_nonempty(field: &str, value: Option<&str>) -> Result<(), String> {
    if value.is_none_or(|value| value.trim().is_empty() || value.len() > 4_096) {
        return Err(format!("workspace publish journal {field} is required"));
    }
    Ok(())
}

fn validate_optional_digest(field: &str, value: Option<&str>) -> Result<(), String> {
    value.map_or(Ok(()), |value| validate_digest(field, value))
}

fn validate_previous_digest(value: Option<&str>) -> Result<(), String> {
    let value =
        value.ok_or_else(|| "workspace publish journal previous digest is required".to_owned())?;
    validate_digest("previous_event_digest", value)
}

fn validate_identifier(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
    {
        return Err(format!("workspace publish journal {field} is not portable"));
    }
    Ok(())
}

fn validate_digest(field: &str, value: &str) -> Result<(), String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(format!(
            "workspace publish journal {field} must be a sha256 digest"
        ));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "workspace publish journal {field} must be a 64-character sha256 digest"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    fn identity() -> WorkspacePublishJournalIdentityV1 {
        WorkspacePublishJournalIdentityV1::new(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            digest('a'),
            digest('b'),
            "rename-config",
        )
        .expect("identity")
    }

    fn settled_effect(
        identity: &WorkspacePublishJournalIdentityV1,
        run_id: Uuid,
        previous_event_digest: String,
        invocation_key: &str,
    ) -> WorkspacePublishJournalEventV1 {
        WorkspacePublishJournalEventV1 {
            schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
            identity: identity.clone(),
            phase: WorkspacePublishJournalPhase::EffectSettled,
            run_id,
            invocation_key: Some(invocation_key.into()),
            effect_id: Some(Uuid::new_v4()),
            operation: Some(WorkspaceEffectKind::Write),
            declared_write_set: vec!["config/app.toml".into()],
            workspace_status: Some(WorkspaceEffectStatus::Published),
            request_digest: Some(digest('c')),
            receipt_digest: Some(digest('d')),
            receipt_event_id: Some(Uuid::new_v4()),
            evidence_id: Some(Uuid::new_v4()),
            result_event_id: Some(Uuid::new_v4()),
            suspension_checkpoint_digest: None,
            terminal_status: None,
            previous_event_digest: Some(previous_event_digest),
            event_digest: String::new(),
        }
        .seal()
        .expect("settled effect")
    }

    #[test]
    fn journal_identity_is_stable_across_run_attempts() {
        let first = identity();
        let second = WorkspacePublishJournalIdentityV1::new(
            first.company_id,
            first.task_id,
            first.plan_digest.clone(),
            first.input_digest.clone(),
            first.journal_key.clone(),
        )
        .expect("second identity");
        assert_eq!(first.journal_id, second.journal_id);
    }

    #[test]
    fn replay_marks_a_failed_partial_publish_for_reconciliation() {
        let identity = identity();
        let run_id = Uuid::new_v4();
        let begun = began_event(identity.clone(), run_id).seal().expect("begun");
        let effect = settled_effect(
            &identity,
            run_id,
            begun.event_digest.clone(),
            "write-config",
        );
        let terminal = WorkspacePublishJournalEventV1 {
            schema: WORKSPACE_PUBLISH_JOURNAL_EVENT_SCHEMA_V1.into(),
            identity: identity.clone(),
            phase: WorkspacePublishJournalPhase::Terminal,
            run_id,
            invocation_key: None,
            effect_id: None,
            operation: None,
            declared_write_set: Vec::new(),
            workspace_status: None,
            request_digest: None,
            receipt_digest: None,
            receipt_event_id: None,
            evidence_id: None,
            result_event_id: None,
            suspension_checkpoint_digest: None,
            terminal_status: Some(WorkspacePublishJournalTerminalStatus::ReconciliationRequired),
            previous_event_digest: Some(effect.event_digest.clone()),
            event_digest: String::new(),
        }
        .seal()
        .expect("terminal");

        let projection = replay_workspace_publish_journal(
            &identity,
            [
                (Uuid::new_v4(), begun),
                (Uuid::new_v4(), effect),
                (Uuid::new_v4(), terminal),
            ],
        )
        .expect("replay")
        .expect("projection");
        assert_eq!(projection.published_write_count(), 1);
        assert!(projection.needs_reconciliation());
    }

    #[test]
    fn replay_rejects_duplicate_effect_invocations() {
        let identity = identity();
        let run_id = Uuid::new_v4();
        let begun = began_event(identity.clone(), run_id).seal().expect("begun");
        let first = settled_effect(
            &identity,
            run_id,
            begun.event_digest.clone(),
            "write-config",
        );
        let second = settled_effect(
            &identity,
            run_id,
            first.event_digest.clone(),
            "write-config",
        );

        assert!(
            replay_workspace_publish_journal(
                &identity,
                [
                    (Uuid::new_v4(), begun),
                    (Uuid::new_v4(), first),
                    (Uuid::new_v4(), second),
                ],
            )
            .is_err()
        );
    }
}
