//! Typed, transport-neutral workspace effects.
//!
//! A workspace is persistent state, so a shell command, an MCP request, or a
//! UI gesture is not itself the authority for a document mutation. Each edge
//! must instead lower into a [`WorkspaceEffect`]: a sealed declaration of its
//! workspace identity, operation, precondition, and complete write set. The
//! executor publishes only through the governed Hashline boundary and returns
//! a receipt with the observed proof and lease authority.
//!
//! The executor implements the v1 operation vocabulary where a safe publisher
//! exists. Text writes and patches lower through Hashline; regular-file
//! metadata, directory creation, rename, delete, read, and stat use the same
//! containment, lease, revision, and receipt seams. Directory metadata is
//! explicitly refused until it has a descriptor-safe publisher. No operation
//! falls back to an ambient shell or an untracked filesystem mutation.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use base64::Engine;
pub use hsm_api_contract::{WorkspaceEffectKind, WorkspaceEffectOperation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use super::{
    agent_file_leases::{self, AcquireOutcome, AcquireRequest, Lease, LeaseMode},
    governed_effect::canonical_digest,
    pre_write_guardrails, workspace_hashline,
};
use crate::tools::file_revision::{require_revision, PublicationGuard};

pub const WORKSPACE_EFFECT_SCHEMA_V1: &str = "hsm.company_os.workspace_effect.v1";
pub const WORKSPACE_EFFECT_RECEIPT_SCHEMA_V1: &str = "hsm.company_os.workspace_effect_receipt.v1";

/// Server-owned authority bound to a specific workspace execution lane.
///
/// `workspace_id` is a domain-separated digest of the canonical workspace
/// root and its company/task ownership. Actor and run scope remain separate
/// authority facts, rather than changing the identity of the workspace they
/// act on. The root path itself is never projected into a model-visible
/// receipt.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceEffectAuthority {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub actor: String,
    pub workspace_id: String,
}

impl WorkspaceEffectAuthority {
    pub fn for_workspace(
        company_id: Uuid,
        task_id: Uuid,
        run_id: Option<Uuid>,
        actor: impl Into<String>,
        workspace_root: &Path,
    ) -> Result<Self, String> {
        let actor = actor.into();
        if actor.trim().is_empty() || actor.len() > 256 || actor.chars().any(char::is_control) {
            return Err("workspace effect actor must be 1..=256 non-control characters".into());
        }
        let root = workspace_root
            .canonicalize()
            .map_err(|error| format!("workspace root must be canonicalizable: {error}"))?;
        let workspace_id = canonical_digest(&json!({
            "schema": "hsm.company_os.workspace_identity.v1",
            "company_id": company_id,
            "task_id": task_id,
            "canonical_root": root.to_string_lossy(),
        }));
        Ok(Self {
            company_id,
            task_id,
            run_id,
            actor,
            workspace_id,
        })
    }
}

/// An immutable mutation declaration. The request digest seals the operation,
/// authority scope, and exact write set so transport adapters cannot change one
/// after it has been admitted.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceEffect {
    pub schema: String,
    pub effect_id: Uuid,
    pub authority: WorkspaceEffectAuthority,
    pub operation: WorkspaceEffectOperation,
    pub declared_write_set: Vec<String>,
    pub request_digest: String,
}

impl WorkspaceEffect {
    pub fn new(
        authority: WorkspaceEffectAuthority,
        operation: WorkspaceEffectOperation,
    ) -> Result<Self, String> {
        Self::with_effect_id(Uuid::new_v4(), authority, operation)
    }

    fn with_effect_id(
        effect_id: Uuid,
        authority: WorkspaceEffectAuthority,
        operation: WorkspaceEffectOperation,
    ) -> Result<Self, String> {
        operation.validate()?;
        let declared_write_set = operation.declared_write_set();
        let request_digest = effect_digest(effect_id, &authority, &operation, &declared_write_set);
        Ok(Self {
            schema: WORKSPACE_EFFECT_SCHEMA_V1.to_owned(),
            effect_id,
            authority,
            operation,
            declared_write_set,
            request_digest,
        })
    }

    /// Host-only constructor used when a sealed executable-plan node already
    /// carries its stable effect identity. Transport callers should use
    /// [`WorkspaceEffect::new`] so the host mints a fresh identity.
    pub(crate) fn with_effect_id_for_runtime(
        effect_id: Uuid,
        authority: WorkspaceEffectAuthority,
        operation: WorkspaceEffectOperation,
    ) -> Result<Self, String> {
        Self::with_effect_id(effect_id, authority, operation)
    }

    /// Lowers the existing RLM `write`/`edit` vocabulary into this common IR.
    /// Other edges should call [`WorkspaceEffect::new`] with their own typed
    /// operation rather than reinterpreting a shell command.
    pub fn from_rlm_tool(
        authority: WorkspaceEffectAuthority,
        tool_name: &str,
        params: &Value,
    ) -> Result<Self, String> {
        let required = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("{name} parameter is required"))
        };
        let optional_digest = || {
            let Some(value) = params.get("expected_file_digest") else {
                return Ok(None);
            };
            if value.is_null() {
                return Ok(None);
            }
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| Some(value.to_owned()))
                .ok_or_else(|| "expected_file_digest must be a non-empty string".to_owned())
        };
        let operation = match tool_name {
            "write" => WorkspaceEffectOperation::Write {
                path: required("path")?,
                content: params
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| "content parameter is required".to_owned())?,
                expected_file_digest: optional_digest()?,
            },
            "edit" => WorkspaceEffectOperation::Patch {
                path: required("path")?,
                old_string: required("old_string")?,
                new_string: params
                    .get("new_string")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| "new_string parameter is required".to_owned())?,
                expected_file_digest: optional_digest()?
                    .ok_or_else(|| "expected_file_digest is required for patch".to_owned())?,
            },
            other => return Err(format!("unsupported RLM workspace effect tool: {other}")),
        };
        Self::new(authority, operation)
    }

    pub fn verify_integrity(&self) -> Result<(), String> {
        if self.schema != WORKSPACE_EFFECT_SCHEMA_V1 {
            return Err("workspace effect schema is unsupported".into());
        }
        self.operation.validate()?;
        let expected_write_set = self.operation.declared_write_set();
        if self.declared_write_set != expected_write_set {
            return Err("workspace effect declared write set does not match its operation".into());
        }
        let expected_digest = effect_digest(
            self.effect_id,
            &self.authority,
            &self.operation,
            &self.declared_write_set,
        );
        if self.request_digest != expected_digest {
            return Err("workspace effect request digest does not match its declaration".into());
        }
        Ok(())
    }

    pub fn kind(&self) -> WorkspaceEffectKind {
        self.operation.kind()
    }
}

fn effect_digest(
    effect_id: Uuid,
    authority: &WorkspaceEffectAuthority,
    operation: &WorkspaceEffectOperation,
    declared_write_set: &[String],
) -> String {
    canonical_digest(&json!({
        "schema": WORKSPACE_EFFECT_SCHEMA_V1,
        "effect_id": effect_id,
        "authority": authority,
        "operation": operation,
        "declared_write_set": declared_write_set,
    }))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEffectStatus {
    Published,
    Refused,
    ReconciliationRequired,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceEffectFailure {
    pub code: String,
}

/// A durable-projection-ready receipt. `receipt_event_id` names the Company OS
/// governance event when recording succeeded; it is intentionally excluded
/// from the receipt digest because the event is the receipt's storage address,
/// not its semantic content.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceEffectReceipt {
    pub schema: String,
    pub effect_id: Uuid,
    pub request_digest: String,
    pub authority: WorkspaceEffectAuthority,
    pub operation: WorkspaceEffectKind,
    pub declared_write_set: Vec<String>,
    pub status: WorkspaceEffectStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<hsm_hashline::ChangedFileProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<workspace_hashline::GovernedFileLeaseReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leases: Vec<workspace_hashline::GovernedFileLeaseReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<WorkspaceEffectFailure>,
    pub receipt_persisted: bool,
    pub receipt_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_event_id: Option<Uuid>,
}

impl WorkspaceEffectReceipt {
    pub fn is_confirmed_publish(&self) -> bool {
        self.status == WorkspaceEffectStatus::Published && self.receipt_persisted
    }

    pub fn model_message(&self) -> String {
        match self.status {
            WorkspaceEffectStatus::Published => format!(
                "Published {} workspace effect {}",
                self.operation.as_str(),
                self.effect_id
            ),
            WorkspaceEffectStatus::Refused => format!(
                "Workspace effect refused: {}",
                self.failure
                    .as_ref()
                    .map(|failure| failure.code.as_str())
                    .unwrap_or("workspace_effect_refused")
            ),
            WorkspaceEffectStatus::ReconciliationRequired => format!(
                "Workspace effect requires reconciliation: {}",
                self.failure
                    .as_ref()
                    .map(|failure| failure.code.as_str())
                    .unwrap_or("workspace_effect_reconciliation_required")
            ),
        }
    }

    pub fn metadata(&self) -> Value {
        json!({
            "governed": "hashline",
            "path": self.proof.as_ref().map(|proof| &proof.path),
            "pre_digest": self.pre_digest,
            "post_digest": self.post_digest,
            "created": self.created,
            "ops_applied": self.proof.as_ref().map(|proof| proof.ops_applied),
            "old_line_count": self.proof.as_ref().map(|proof| proof.old_line_count),
            "new_line_count": self.proof.as_ref().map(|proof| proof.new_line_count),
            "new_file_digest": self.proof.as_ref().map(|proof| &proof.new_file_digest),
            "output": self.output,
            "workspace_effect": self,
        })
    }

    /// Verify the content-addressed receipt independently of where its
    /// governance event is stored.  `receipt_event_id` intentionally is not
    /// part of the digest: it is an address assigned by Postgres after the
    /// semantic receipt is sealed.
    pub fn verify_integrity(&self) -> Result<(), String> {
        if self.schema != WORKSPACE_EFFECT_RECEIPT_SCHEMA_V1 {
            return Err("workspace effect receipt schema is unsupported".into());
        }
        if self.effect_id.is_nil() {
            return Err("workspace effect receipt effect id must be non-nil".into());
        }
        if self.request_digest.trim().is_empty() {
            return Err("workspace effect receipt request digest is required".into());
        }
        let mut expected = self.clone();
        expected.refresh_digest();
        if self.receipt_digest != expected.receipt_digest {
            return Err("workspace effect receipt digest does not match its payload".into());
        }
        Ok(())
    }

    /// Verify that a durable receipt is the receipt for this exact sealed
    /// effect, rather than merely sharing an ID or workspace.  This is the
    /// recovery boundary used after a process dies between file publication
    /// and the scheduler's `task_events` evidence transaction.
    pub fn verify_persisted_for(&self, effect: &WorkspaceEffect) -> Result<(), String> {
        effect.verify_integrity()?;
        self.verify_integrity()?;
        if !self.receipt_persisted {
            return Err("workspace effect recovery receipt is not marked persisted".into());
        }
        if self.effect_id != effect.effect_id
            || self.request_digest != effect.request_digest
            || self.authority != effect.authority
            || self.operation != effect.kind()
            || self.declared_write_set != effect.declared_write_set
        {
            return Err(
                "workspace effect recovery receipt does not match its sealed effect".into(),
            );
        }
        Ok(())
    }

    fn refresh_digest(&mut self) {
        self.receipt_digest = canonical_digest(&json!({
            "schema": &self.schema,
            "effect_id": self.effect_id,
            "request_digest": &self.request_digest,
            "authority": &self.authority,
            "operation": self.operation,
            "declared_write_set": &self.declared_write_set,
            "status": self.status,
            "pre_digest": &self.pre_digest,
            "post_digest": &self.post_digest,
            "proof": &self.proof,
            "lease": &self.lease,
            "leases": &self.leases,
            "created": self.created,
            "output": &self.output,
            "failure": &self.failure,
            "receipt_persisted": self.receipt_persisted,
        }));
    }
}

/// Executes the first publication slice. It has no shell fallback: every
/// supported mutation reaches Hashline or its equivalent descriptor-safe
/// publisher, and every unsupported operation is a typed refusal until its
/// own safely-governed implementation is added.
pub async fn execute_workspace_effect(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
) -> WorkspaceEffectReceipt {
    let validation = effect
        .verify_integrity()
        .and_then(|()| verify_workspace_binding(&effect.authority, workspace_root));
    let mut receipt = match validation {
        Ok(()) => match load_persisted_workspace_effect_receipt(pool, effect).await {
            // A prior process may have published the file and committed this
            // governance receipt just before it lost the scheduler's step
            // evidence/checkpoint transaction.  Reuse the exact durable
            // receipt instead of replaying a write against a changed tree.
            Ok(Some(receipt)) => return receipt,
            Ok(None) => execute_valid_effect(pool, workspace_root, effect).await,
            // If the durable receipt store cannot answer whether this
            // deterministic effect already ran, a retry is unsafe.  The
            // caller gets an explicit reconciliation state rather than a
            // best-effort replay of persistent state.
            Err(error) => {
                tracing::warn!(
                    effect_id = %effect.effect_id,
                    %error,
                    "workspace effect receipt recovery lookup failed"
                );
                let receipt =
                    reconciliation_receipt(effect, "workspace_effect_receipt_recovery_failed");
                // A malformed or ambiguous durable history must not be
                // obscured by appending another receipt under the same
                // deterministic effect identity.  Keep the uncertainty
                // visible in the task ledger and leave reconciliation to an
                // explicit operator path.
                persist_task_refusal_receipt(pool, &receipt).await;
                return receipt;
            }
        },
        Err(error) => refused_receipt(effect, failure_code(&error)),
    };

    // The durable projection must contain the same semantic receipt returned
    // to the caller. Its storage event ID is deliberately outside the receipt
    // digest, so it can be filled in after INSERT without changing the proof.
    receipt.receipt_persisted = true;
    receipt.refresh_digest();
    match persist_receipt(pool, &receipt).await {
        Ok(event_id) => {
            receipt.receipt_event_id = Some(event_id);
        }
        Err(error) => {
            // An INSERT may have committed even when the client lost its
            // response.  Check the durable identity before returning any
            // receipt state; otherwise a normal retry could turn a scheduler
            // crash into a second filesystem mutation or duplicate a refusal
            // history under the same deterministic effect identity.
            match load_persisted_workspace_effect_receipt(pool, effect).await {
                Ok(Some(existing)) => return existing,
                Err(recovery_error) => tracing::warn!(
                    effect_id = %effect.effect_id,
                    %error,
                    %recovery_error,
                    "workspace effect receipt persistence and recovery both failed"
                ),
                Ok(None) => tracing::warn!(
                    effect_id = %effect.effect_id,
                    %error,
                    "workspace effect receipt persistence failed without a recoverable durable receipt"
                ),
            }
            if receipt.status == WorkspaceEffectStatus::Published {
                // Publication occurred before the governance receipt could be
                // recorded. Do not let the caller retry as though nothing
                // happened.
                receipt.status = WorkspaceEffectStatus::ReconciliationRequired;
                receipt.receipt_persisted = false;
                receipt.failure = Some(WorkspaceEffectFailure {
                    code: "workspace_effect_receipt_persistence_failed".into(),
                });
                receipt.refresh_digest();
            } else {
                // No persistent mutation is confirmed for a refusal, so
                // retain its state while exposing that the durable projection
                // failed. A later retry can recover an INSERT whose response
                // was lost, but it must never append a duplicate receipt.
                receipt.receipt_persisted = false;
                receipt.refresh_digest();
            }
        }
    }
    if receipt.status != WorkspaceEffectStatus::Published {
        persist_task_refusal_receipt(pool, &receipt).await;
    }
    receipt
}

/// Load the one durable governance receipt for an exact effect identity.
///
/// This deliberately rejects an absent, malformed, or duplicate receipt
/// history instead of choosing a convenient row.  The effect ID is stable for
/// an executable-plan invocation, so returning a matching persisted receipt
/// lets the scheduler finish its missing `task_events` evidence/checkpoint
/// transaction without reissuing the filesystem operation.
pub async fn load_persisted_workspace_effect_receipt(
    pool: &PgPool,
    effect: &WorkspaceEffect,
) -> Result<Option<WorkspaceEffectReceipt>, String> {
    effect.verify_integrity()?;
    let rows: Vec<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id, action, payload FROM governance_events \
         WHERE company_id=$1 AND subject_type='workspace_effect' AND subject_id=$2 \
         ORDER BY created_at ASC, id ASC LIMIT 2",
    )
    .bind(effect.authority.company_id)
    .bind(effect.effect_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(|error| format!("workspace effect receipt lookup failed: {error}"))?;
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() != 1 {
        return Err("workspace effect receipt history is ambiguous".into());
    }
    let (event_id, action, payload) = rows.into_iter().next().expect("one receipt row");
    let mut receipt: WorkspaceEffectReceipt = serde_json::from_value(payload.0)
        .map_err(|error| format!("workspace effect receipt payload is invalid: {error}"))?;
    if receipt
        .receipt_event_id
        .is_some_and(|stored_event_id| stored_event_id != event_id)
    {
        return Err("workspace effect receipt event address does not match its ledger row".into());
    }
    receipt.receipt_event_id = Some(event_id);
    receipt.verify_persisted_for(effect)?;
    if action != governance_action_for_status(receipt.status) {
        return Err("workspace effect receipt governance action does not match its status".into());
    }
    Ok(Some(receipt))
}

/// A workspace effect is task-scoped authority. Keep a refusal visible in the
/// task ledger as well as its governance receipt, so a model cannot mistake a
/// failed publish for an absent attempt after reconnecting to the task.
/// Ledger append failure is deliberately non-controlling: it must not turn the
/// original refusal into permission or hide its actionable status.
async fn persist_task_refusal_receipt(pool: &PgPool, receipt: &WorkspaceEffectReceipt) {
    let reason = match receipt.status {
        WorkspaceEffectStatus::Refused => "workspace_effect_refused",
        WorkspaceEffectStatus::ReconciliationRequired => "workspace_effect_reconciliation_required",
        WorkspaceEffectStatus::Published => return,
    };
    let payload = json!({
        "reason": reason,
        "code": receipt.failure.as_ref().map(|failure| &failure.code),
        "effectId": receipt.effect_id,
        "requestDigest": receipt.request_digest.clone(),
        "receiptDigest": receipt.receipt_digest.clone(),
        "receiptEventId": receipt.receipt_event_id,
        "receiptPersisted": receipt.receipt_persisted,
        "filePublicationStarted": receipt.status == WorkspaceEffectStatus::ReconciliationRequired,
    });
    if let Err(error) = super::execution_log::append(
        pool,
        receipt.authority.task_id,
        receipt.authority.company_id,
        "dispatch_refused",
        &receipt.authority.actor,
        payload,
    )
    .await
    {
        tracing::warn!(
            effect_id = %receipt.effect_id,
            %error,
            "workspace effect refusal could not be appended to task_events"
        );
    }
}

fn verify_workspace_binding(
    authority: &WorkspaceEffectAuthority,
    workspace_root: &Path,
) -> Result<(), String> {
    let actual = WorkspaceEffectAuthority::for_workspace(
        authority.company_id,
        authority.task_id,
        authority.run_id,
        authority.actor.clone(),
        workspace_root,
    )?;
    if actual.workspace_id != authority.workspace_id {
        return Err("workspace effect authority does not bind this workspace root".into());
    }
    Ok(())
}

async fn execute_valid_effect(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
) -> WorkspaceEffectReceipt {
    let result: Result<WorkspacePublishedOutcome, String> = match &effect.operation {
        WorkspaceEffectOperation::Read { path } => {
            execute_read(workspace_root, path).map_err(|error| format!("{error:#}"))
        }
        WorkspaceEffectOperation::Stat { path } => {
            execute_stat(workspace_root, path).map_err(|error| format!("{error:#}"))
        }
        WorkspaceEffectOperation::Write {
            path,
            content,
            expected_file_digest,
        } => match require_existing_parent(workspace_root, path) {
            Ok(()) => workspace_hashline::governed_write_existing_parent_for_run(
                pool,
                workspace_root,
                effect.authority.company_id,
                Some(effect.authority.task_id),
                effect.authority.run_id,
                &effect.authority.actor,
                path,
                content,
                expected_file_digest.as_deref(),
            )
            .await
            .map(WorkspacePublishedOutcome::from_hashline)
            .map_err(|error| format!("{error:#}")),
            Err(error) => Err(error),
        },
        WorkspaceEffectOperation::Patch {
            path,
            old_string,
            new_string,
            expected_file_digest,
        } => workspace_hashline::governed_edit_receipted_for_run(
            pool,
            workspace_root,
            effect.authority.company_id,
            Some(effect.authority.task_id),
            effect.authority.run_id,
            &effect.authority.actor,
            path,
            old_string,
            new_string,
            Some(expected_file_digest),
        )
        .await
        .map(WorkspacePublishedOutcome::from_hashline)
        .map_err(|error| format!("{error:#}")),
        WorkspaceEffectOperation::Mkdir { path } => {
            execute_mkdir(pool, workspace_root, effect, path).await
        }
        WorkspaceEffectOperation::Rename {
            from_path,
            to_path,
            expected_source_file_digest,
            expected_destination_file_digest,
        } => {
            execute_rename(
                pool,
                workspace_root,
                effect,
                from_path,
                to_path,
                expected_source_file_digest,
                expected_destination_file_digest.as_deref(),
            )
            .await
        }
        WorkspaceEffectOperation::Delete {
            path,
            expected_file_digest,
        } => execute_delete(pool, workspace_root, effect, path, expected_file_digest).await,
        WorkspaceEffectOperation::SetMetadata {
            path,
            expected_file_digest,
            unix_mode,
        } => match (expected_file_digest.as_deref(), unix_mode) {
            (Some(expected_file_digest), Some(unix_mode)) => {
                execute_set_metadata(
                    pool,
                    workspace_root,
                    effect,
                    path,
                    expected_file_digest,
                    *unix_mode,
                )
                .await
            }
            _ => Err("workspace effect metadata declaration was not sealed".into()),
        },
    };

    match result {
        Ok(outcome) => published_receipt(effect, outcome),
        Err(error) => {
            let message = error;
            let status = if message.contains("file_publication_completed_receipt_failed") {
                WorkspaceEffectStatus::ReconciliationRequired
            } else {
                WorkspaceEffectStatus::Refused
            };
            let mut receipt = receipt_base(effect, status);
            receipt.failure = Some(WorkspaceEffectFailure {
                code: failure_code(&message),
            });
            receipt.refresh_digest();
            receipt
        }
    }
}

#[derive(Default)]
struct WorkspacePublishedOutcome {
    proof: Option<hsm_hashline::ChangedFileProof>,
    leases: Vec<workspace_hashline::GovernedFileLeaseReceipt>,
    created: Option<bool>,
    output: Option<Value>,
    pre_digest: Option<String>,
    post_digest: Option<String>,
}

impl WorkspacePublishedOutcome {
    fn from_hashline(outcome: workspace_hashline::GovernedEditResult) -> Self {
        Self {
            pre_digest: Some(outcome.proof.old_file_digest.clone()),
            post_digest: Some(outcome.proof.new_file_digest.clone()),
            proof: Some(outcome.proof),
            leases: vec![outcome.lease],
            created: Some(outcome.created),
            ..Self::default()
        }
    }
}

/// A file write must not sneak an implicit `create_dir_all` through the
/// Hashline compatibility layer. Requiring an existing, contained parent makes
/// the eventual `mkdir` effect the only way to create persistent directories.
fn require_existing_parent(workspace_root: &Path, path: &str) -> Result<(), String> {
    let root = workspace_root
        .canonicalize()
        .map_err(|error| format!("workspace root must be canonicalizable: {error}"))?;
    let target = root.join(path);
    let parent = target
        .parent()
        .ok_or_else(|| "workspace effect path has no parent".to_owned())?;
    let parent = parent.canonicalize().map_err(|_| {
        "workspace_effect_parent_mkdir_required: write parent is missing; publish mkdir first"
            .to_owned()
    })?;
    if !parent.is_dir() || !parent.starts_with(&root) {
        return Err("workspace_effect_parent_mkdir_required: write parent is not contained".into());
    }
    Ok(())
}

fn published_receipt(
    effect: &WorkspaceEffect,
    outcome: WorkspacePublishedOutcome,
) -> WorkspaceEffectReceipt {
    let mut receipt = receipt_base(effect, WorkspaceEffectStatus::Published);
    receipt.pre_digest = outcome.pre_digest;
    receipt.post_digest = outcome.post_digest;
    receipt.proof = outcome.proof;
    receipt.leases = outcome.leases;
    receipt.lease = receipt.leases.first().cloned();
    receipt.created = outcome.created;
    receipt.output = outcome.output;
    receipt.refresh_digest();
    receipt
}

fn refused_receipt(effect: &WorkspaceEffect, code: String) -> WorkspaceEffectReceipt {
    let mut receipt = receipt_base(effect, WorkspaceEffectStatus::Refused);
    receipt.failure = Some(WorkspaceEffectFailure { code });
    receipt.refresh_digest();
    receipt
}

fn reconciliation_receipt(
    effect: &WorkspaceEffect,
    code: impl Into<String>,
) -> WorkspaceEffectReceipt {
    let mut receipt = receipt_base(effect, WorkspaceEffectStatus::ReconciliationRequired);
    receipt.failure = Some(WorkspaceEffectFailure { code: code.into() });
    receipt.refresh_digest();
    receipt
}

fn receipt_base(effect: &WorkspaceEffect, status: WorkspaceEffectStatus) -> WorkspaceEffectReceipt {
    WorkspaceEffectReceipt {
        schema: WORKSPACE_EFFECT_RECEIPT_SCHEMA_V1.to_owned(),
        effect_id: effect.effect_id,
        request_digest: effect.request_digest.clone(),
        authority: effect.authority.clone(),
        operation: effect.kind(),
        declared_write_set: effect.declared_write_set.clone(),
        status,
        pre_digest: None,
        post_digest: None,
        proof: None,
        lease: None,
        leases: Vec::new(),
        created: None,
        output: None,
        failure: None,
        receipt_persisted: false,
        receipt_digest: String::new(),
        receipt_event_id: None,
    }
}

fn failure_code(message: &str) -> String {
    if message.contains("file_publication_completed_receipt_failed") {
        "file_publication_completed_receipt_failed".into()
    } else if let Some(code) = message
        .split(':')
        .next()
        .filter(|candidate| candidate.starts_with("file_revision_"))
    {
        code.to_owned()
    } else if message.contains("old string not found") {
        "patch_target_missing".into()
    } else if message.contains("workspace_effect_parent_mkdir_required") {
        "workspace_effect_parent_mkdir_required".into()
    } else if message.contains("not implemented") {
        "workspace_effect_not_implemented".into()
    } else if message.contains("write set") || message.contains("request digest") {
        "workspace_effect_integrity_failed".into()
    } else {
        "workspace_effect_refused".into()
    }
}

const MAX_WORKSPACE_READ_BYTES: u64 = 2 * 1024 * 1024;
const WORKSPACE_EFFECT_LEASE_TTL_SECONDS: i64 = 60;

fn resolve_effect_path(workspace_root: &Path, path: &str) -> Result<PathBuf, String> {
    workspace_hashline::resolve_workspace_path(workspace_root, path)
        .map_err(|error| format!("workspace effect path resolution failed: {error:#}"))
}

async fn acquire_effect_lease(
    pool: &PgPool,
    effect: &WorkspaceEffect,
    path: &str,
) -> Result<Lease, String> {
    match agent_file_leases::acquire(
        pool,
        AcquireRequest {
            company_id: effect.authority.company_id,
            task_id: Some(effect.authority.task_id),
            run_id: effect.authority.run_id,
            agent_id: &effect.authority.actor,
            path,
            mode: LeaseMode::Exclusive,
            ttl_seconds: WORKSPACE_EFFECT_LEASE_TTL_SECONDS,
        },
    )
    .await
    .map_err(|error| format!("workspace effect lease acquisition failed: {error:#}"))?
    {
        AcquireOutcome::Acquired(lease) => Ok(lease),
        AcquireOutcome::Conflict {
            holder_agent_id,
            holder_mode,
            ..
        } => Err(format!(
            "workspace effect lease conflict with {holder_agent_id} ({holder_mode:?})"
        )),
    }
}

async fn release_effect_lease(pool: &PgPool, lease: &Lease) {
    if let Err(error) = agent_file_leases::release(pool, lease.company_id, &lease.fence).await {
        tracing::warn!(lease_id = %lease.id, %error, "workspace effect lease release failed");
    }
}

fn digest_file(path: &Path) -> Result<(Vec<u8>, String), String> {
    let bytes = fs::read(path).map_err(|error| format!("reading file failed: {error}"))?;
    if bytes.len() as u64 > MAX_WORKSPACE_READ_BYTES {
        return Err(format!(
            "workspace effect file exceeds {MAX_WORKSPACE_READ_BYTES} byte read limit"
        ));
    }
    let digest = hsm_hashline::file_digest(&bytes);
    Ok((bytes, digest))
}

fn metadata_value(path: &str, metadata: &fs::Metadata) -> Value {
    let file_type = if metadata.is_dir() {
        "directory"
    } else if metadata.is_file() {
        "file"
    } else {
        "other"
    };
    #[cfg(unix)]
    let mode = metadata.mode() & 0o7777;
    #[cfg(not(unix))]
    let mode = 0;
    json!({
        "path": path,
        "exists": true,
        "file_type": file_type,
        "bytes": metadata.len(),
        "mode": mode,
        "readonly": metadata.permissions().readonly(),
    })
}

fn metadata_digest(path: &str, metadata: &fs::Metadata) -> String {
    canonical_digest(&metadata_value(path, metadata))
}

fn regular_file_metadata(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("workspace effect metadata failed: {error}"))?;
    if !metadata.is_file() {
        return Err("workspace effect target must be a regular file".into());
    }
    Ok(metadata)
}

fn execute_read(
    workspace_root: &Path,
    path: &str,
) -> Result<WorkspacePublishedOutcome, anyhow::Error> {
    let file = resolve_effect_path(workspace_root, path).map_err(|error| anyhow::anyhow!(error))?;
    // Validates the target is a regular file; the stat itself is not used for
    // the reported size below, since that must reflect the bytes actually read.
    let _metadata = regular_file_metadata(&file).map_err(|error| anyhow::anyhow!(error))?;
    let (bytes, digest) = digest_file(&file).map_err(|error| anyhow::anyhow!(error))?;
    let bytes_read = bytes.len();
    let output = match String::from_utf8(bytes.clone()) {
        Ok(content) => json!({
            "path": path,
            "content": content,
            "file_digest": digest,
            "bytes": bytes_read,
        }),
        Err(_) => json!({
            "path": path,
            "content_base64": base64::engine::general_purpose::STANDARD.encode(bytes),
            "file_digest": digest,
            "bytes": bytes_read,
        }),
    };
    Ok(WorkspacePublishedOutcome {
        output: Some(output),
        pre_digest: Some(digest.clone()),
        post_digest: Some(digest),
        ..WorkspacePublishedOutcome::default()
    })
}

fn execute_stat(
    workspace_root: &Path,
    path: &str,
) -> Result<WorkspacePublishedOutcome, anyhow::Error> {
    let file = resolve_effect_path(workspace_root, path).map_err(|error| anyhow::anyhow!(error))?;
    let metadata = match fs::symlink_metadata(&file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WorkspacePublishedOutcome {
                output: Some(json!({"path": path, "exists": false})),
                ..WorkspacePublishedOutcome::default()
            });
        }
        Err(error) => return Err(anyhow::anyhow!("workspace effect stat failed: {error}")),
    };
    let digest = if metadata.is_file() {
        Some(
            digest_file(&file)
                .map_err(|error| anyhow::anyhow!(error))?
                .1,
        )
    } else {
        Some(metadata_digest(path, &metadata))
    };
    Ok(WorkspacePublishedOutcome {
        output: Some(metadata_value(path, &metadata)),
        pre_digest: digest.clone(),
        post_digest: digest,
        ..WorkspacePublishedOutcome::default()
    })
}

async fn execute_mkdir(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
    path: &str,
) -> Result<WorkspacePublishedOutcome, String> {
    let lease = acquire_effect_lease(pool, effect, path).await?;
    let result = async {
        let root = workspace_root
            .canonicalize()
            .map_err(|error| format!("workspace root must be canonicalizable: {error}"))?;
        // Resolve through the same symlink-safe containment seam as every
        // other workspace operation. A raw `root.join(path)` would allow an
        // existing symlink at the mkdir target to be mistaken for a contained
        // directory (and would report metadata from outside the workspace).
        let target = resolve_effect_path(&root, path)?;
        if target.exists() {
            let metadata = fs::symlink_metadata(&target)
                .map_err(|error| format!("mkdir metadata failed: {error}"))?;
            if !metadata.is_dir() {
                return Err(
                    "workspace_effect_target_exists: mkdir target is not a directory".into(),
                );
            }
            let digest = metadata_digest(path, &metadata);
            return Ok(WorkspacePublishedOutcome {
                output: Some(json!({"path": path, "created": false})),
                pre_digest: Some(digest.clone()),
                post_digest: Some(digest),
                created: Some(false),
                ..WorkspacePublishedOutcome::default()
            });
        }
        let parent = target
            .parent()
            .ok_or_else(|| "mkdir target has no parent".to_owned())?;
        let parent = parent.canonicalize().map_err(|_| {
            "workspace_effect_parent_mkdir_required: mkdir parent is missing".to_owned()
        })?;
        if !parent.starts_with(&root) || !parent.is_dir() {
            return Err(
                "workspace_effect_parent_mkdir_required: mkdir parent is outside workspace".into(),
            );
        }
        if let Some(run_id) = effect.authority.run_id {
            // Creation is a write even though there are no current file
            // bytes to fence. Run-level policy still owns the target path
            // (for example, generated directories remain off limits).
            pre_write_guardrails::validate_run_pre_write(
                pool,
                effect.authority.company_id,
                run_id,
                &target,
                None,
                None,
            )
            .await?;
        }
        fs::create_dir(
            parent.join(
                target
                    .file_name()
                    .ok_or_else(|| "mkdir target has no name".to_owned())?,
            ),
        )
        .map_err(|error| format!("mkdir publish failed: {error}"))?;
        let metadata = fs::symlink_metadata(&target)
            .map_err(|error| format!("mkdir post-stat failed: {error}"))?;
        let digest = metadata_digest(path, &metadata);
        Ok(WorkspacePublishedOutcome {
            output: Some(json!({"path": path, "created": true})),
            post_digest: Some(digest),
            created: Some(true),
            ..WorkspacePublishedOutcome::default()
        })
    }
    .await;
    release_effect_lease(pool, &lease).await;
    result.map(|mut outcome| {
        outcome
            .leases
            .push(workspace_hashline::lease_receipt(&lease));
        outcome
    })
}

async fn execute_delete(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
    path: &str,
    expected_file_digest: &str,
) -> Result<WorkspacePublishedOutcome, String> {
    let lease = acquire_effect_lease(pool, effect, path).await?;
    let result = async {
        let file = resolve_effect_path(workspace_root, path)?;
        let guard = PublicationGuard::acquire(&file).map_err(|error| error.to_string())?;
        let current = guard
            .read(MAX_WORKSPACE_READ_BYTES)
            .map_err(|error| error.to_string())?;
        let bytes = current
            .ok_or_else(|| "workspace_effect_target_missing: delete target is absent".to_owned())?;
        let digest = hsm_hashline::file_digest(&bytes);
        require_revision(Some(&bytes), Some(expected_file_digest))
            .map_err(|error| error.to_string())?;
        if let Some(run_id) = effect.authority.run_id {
            pre_write_guardrails::validate_run_pre_write(
                pool,
                effect.authority.company_id,
                run_id,
                &file,
                Some(&bytes),
                Some(expected_file_digest),
            )
            .await?;
        }
        guard.verify_path().map_err(|error| error.to_string())?;
        fs::remove_file(&file).map_err(|error| format!("delete publish failed: {error}"))?;
        Ok(WorkspacePublishedOutcome {
            output: Some(json!({"path": path, "deleted": true})),
            pre_digest: Some(digest),
            created: Some(false),
            ..WorkspacePublishedOutcome::default()
        })
    }
    .await;
    release_effect_lease(pool, &lease).await;
    result.map(|mut outcome| {
        outcome
            .leases
            .push(workspace_hashline::lease_receipt(&lease));
        outcome
    })
}

async fn execute_set_metadata(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
    path: &str,
    expected_file_digest: &str,
    unix_mode: u32,
) -> Result<WorkspacePublishedOutcome, String> {
    let lease = acquire_effect_lease(pool, effect, path).await?;
    let result = async {
        let file = resolve_effect_path(workspace_root, path)?;
        // Metadata is intentionally file-only until directory publication has
        // its own descriptor-safe executor. PublicationGuard rejects links,
        // directories, and special files while holding the parent fence.
        let guard = PublicationGuard::acquire(&file).map_err(|error| error.to_string())?;
        let current_bytes = guard
            .read(MAX_WORKSPACE_READ_BYTES)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                "workspace_effect_target_missing: metadata target is absent".to_owned()
            })?;
        let current_digest = hsm_hashline::file_digest(&current_bytes);
        let metadata = guard
            .regular_file_metadata()
            .map_err(|error| error.to_string())?;
        let before_metadata = metadata_value(path, &metadata);
        require_revision(Some(&current_bytes), Some(expected_file_digest))
            .map_err(|error| error.to_string())?;
        if let Some(run_id) = effect.authority.run_id {
            pre_write_guardrails::validate_run_pre_write(
                pool,
                effect.authority.company_id,
                run_id,
                &file,
                Some(&current_bytes),
                Some(expected_file_digest),
            )
            .await?;
        }
        guard
            .set_unix_mode_if_revision(MAX_WORKSPACE_READ_BYTES, expected_file_digest, unix_mode)
            .map_err(|error| format!("metadata publish failed: {error}"))?;
        let after_metadata = guard
            .regular_file_metadata()
            .map_err(|error| format!("metadata post-stat failed: {error}"))?;
        Ok(WorkspacePublishedOutcome {
            output: Some(json!({
                "path": path,
                "unix_mode": unix_mode,
                "before": before_metadata,
                "after": metadata_value(path, &after_metadata),
                "content_digest": current_digest,
            })),
            pre_digest: Some(current_digest.clone()),
            post_digest: Some(current_digest),
            ..WorkspacePublishedOutcome::default()
        })
    }
    .await;
    release_effect_lease(pool, &lease).await;
    result.map(|mut outcome| {
        outcome
            .leases
            .push(workspace_hashline::lease_receipt(&lease));
        outcome
    })
}

async fn execute_rename(
    pool: &PgPool,
    workspace_root: &Path,
    effect: &WorkspaceEffect,
    from_path: &str,
    to_path: &str,
    expected_source_file_digest: &str,
    expected_destination_file_digest: Option<&str>,
) -> Result<WorkspacePublishedOutcome, String> {
    let source_lease = match agent_file_leases::acquire_rename(
        pool,
        effect.authority.company_id,
        &effect.authority.actor,
        from_path,
        to_path,
        WORKSPACE_EFFECT_LEASE_TTL_SECONDS,
    )
    .await
    .map_err(|error| format!("workspace effect rename lease acquisition failed: {error:#}"))?
    {
        AcquireOutcome::Acquired(lease) => lease,
        AcquireOutcome::Conflict {
            holder_agent_id,
            holder_mode,
            ..
        } => {
            return Err(format!(
                "workspace effect rename lease conflict with {holder_agent_id} ({holder_mode:?})"
            ));
        }
    };
    let destination_lease = agent_file_leases::active_lease(
        pool,
        effect.authority.company_id,
        &effect.authority.actor,
        to_path,
    )
    .await
    .map_err(|error| format!("workspace effect destination lease lookup failed: {error:#}"))?;
    let Some(destination_lease) = destination_lease else {
        release_effect_lease(pool, &source_lease).await;
        return Err("workspace effect rename destination lease missing".into());
    };
    let result = async {
        let source = resolve_effect_path(workspace_root, from_path)?;
        let destination = resolve_effect_path(workspace_root, to_path)?;
        let source_guard = PublicationGuard::acquire(&source).map_err(|error| error.to_string())?;
        let destination_guard = PublicationGuard::acquire(&destination).map_err(|error| error.to_string())?;
        let source_bytes = source_guard
            .read(MAX_WORKSPACE_READ_BYTES)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "workspace_effect_target_missing: rename source is absent".to_owned())?;
        let destination_bytes = destination_guard.read(MAX_WORKSPACE_READ_BYTES).map_err(|error| error.to_string())?;
        require_revision(Some(&source_bytes), Some(expected_source_file_digest)).map_err(|error| error.to_string())?;
        match (destination_bytes.as_deref(), expected_destination_file_digest) {
            (None, None) => {}
            (Some(bytes), Some(expected)) => require_revision(Some(bytes), Some(expected)).map_err(|error| error.to_string())?,
            (Some(_), None) => return Err("workspace_effect_destination_exists: rename requires its current digest before replacement".into()),
            (None, Some(_)) => return Err("workspace_effect_destination_missing: expected destination digest has no target".into()),
        }
        if let Some(run_id) = effect.authority.run_id {
            pre_write_guardrails::validate_run_pre_write(
                pool,
                effect.authority.company_id,
                run_id,
                &source,
                Some(&source_bytes),
                Some(expected_source_file_digest),
            )
            .await?;
            // A rename can replace its destination, so both declared write
            // targets must pass the live run guardrail immediately before
            // publication. Checking only the source would let a rename
            // bypass a path policy that a direct write could not.
            pre_write_guardrails::validate_run_pre_write(
                pool,
                effect.authority.company_id,
                run_id,
                &destination,
                destination_bytes.as_deref(),
                expected_destination_file_digest,
            )
            .await?;
        }
        source_guard.verify_path().map_err(|error| error.to_string())?;
        destination_guard.verify_path().map_err(|error| error.to_string())?;
        fs::rename(&source, &destination).map_err(|error| format!("rename publish failed: {error}"))?;
        let source_digest = hsm_hashline::file_digest(&source_bytes);
        // fs::rename does not touch file bytes, so the post-rename digest is
        // identical to the pre-rename one; reuse it instead of re-hashing the
        // same bytes under a name that implied an independent computation.
        let post_digest = source_digest.clone();
        Ok(WorkspacePublishedOutcome {
            output: Some(json!({"from_path": from_path, "to_path": to_path})),
            pre_digest: Some(source_digest),
            post_digest: Some(post_digest),
            ..WorkspacePublishedOutcome::default()
        })
    }
    .await;
    release_effect_lease(pool, &source_lease).await;
    release_effect_lease(pool, &destination_lease).await;
    result.map(|mut outcome| {
        outcome
            .leases
            .push(workspace_hashline::lease_receipt(&source_lease));
        outcome
            .leases
            .push(workspace_hashline::lease_receipt(&destination_lease));
        outcome
    })
}

async fn persist_receipt(pool: &PgPool, receipt: &WorkspaceEffectReceipt) -> Result<Uuid, String> {
    let action = governance_action_for_status(receipt.status);
    let severity = match receipt.status {
        WorkspaceEffectStatus::Published => "info",
        WorkspaceEffectStatus::Refused | WorkspaceEffectStatus::ReconciliationRequired => "warning",
    };
    let payload = serde_json::to_value(receipt)
        .map_err(|error| format!("workspace effect receipt serialization failed: {error}"))?;
    sqlx::query_scalar(
        "INSERT INTO governance_events \
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin) \
         VALUES ($1, $2, $3, 'workspace_effect', $4, $5, $6, 'system') \
         RETURNING id",
    )
    .bind(receipt.authority.company_id)
    .bind(&receipt.authority.actor)
    .bind(action)
    .bind(receipt.effect_id.to_string())
    .bind(SqlxJson(payload))
    .bind(severity)
    .fetch_one(pool)
    .await
    .map_err(|error| format!("workspace effect receipt persistence failed: {error}"))
}

fn governance_action_for_status(status: WorkspaceEffectStatus) -> &'static str {
    match status {
        WorkspaceEffectStatus::Published => "workspace_effect_published",
        WorkspaceEffectStatus::Refused => "workspace_effect_refused",
        WorkspaceEffectStatus::ReconciliationRequired => "workspace_effect_reconciliation_required",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Workspace effect task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    fn authority(root: &Path) -> WorkspaceEffectAuthority {
        WorkspaceEffectAuthority::for_workspace(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Some(Uuid::from_u128(3)),
            "worker:test",
            root,
        )
        .expect("authority")
    }

    #[test]
    fn write_declares_one_exact_write_target_and_binds_its_precondition() {
        let root = tempfile::tempdir().unwrap();
        let effect = WorkspaceEffect::new(
            authority(root.path()),
            WorkspaceEffectOperation::Write {
                path: "docs/guide.md".into(),
                content: "one".into(),
                expected_file_digest: Some("sha256:before".into()),
            },
        )
        .expect("effect");

        assert_eq!(effect.declared_write_set, ["docs/guide.md"]);
        assert!(effect.verify_integrity().is_ok());
        let value = serde_json::to_value(&effect).unwrap();
        assert!(value["authority"].get("canonical_root").is_none());
    }

    #[test]
    fn rename_declares_both_paths_in_stable_order() {
        let root = tempfile::tempdir().unwrap();
        let effect = WorkspaceEffect::new(
            authority(root.path()),
            WorkspaceEffectOperation::Rename {
                from_path: "z.txt".into(),
                to_path: "a.txt".into(),
                expected_source_file_digest: "sha256:source".into(),
                expected_destination_file_digest: None,
            },
        )
        .expect("effect");

        assert_eq!(effect.declared_write_set, ["a.txt", "z.txt"]);
    }

    #[test]
    fn read_and_stat_never_claim_a_write_set() {
        let root = tempfile::tempdir().unwrap();
        for operation in [
            WorkspaceEffectOperation::Read {
                path: "README.md".into(),
            },
            WorkspaceEffectOperation::Stat {
                path: "README.md".into(),
            },
        ] {
            let effect = WorkspaceEffect::new(authority(root.path()), operation).unwrap();
            assert!(effect.declared_write_set.is_empty());
        }
    }

    #[test]
    fn workspace_identity_is_stable_across_actor_and_run_scope() {
        let root = tempfile::tempdir().unwrap();
        let first = WorkspaceEffectAuthority::for_workspace(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Some(Uuid::from_u128(3)),
            "worker:one",
            root.path(),
        )
        .unwrap();
        let second = WorkspaceEffectAuthority::for_workspace(
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Some(Uuid::from_u128(4)),
            "worker:two",
            root.path(),
        )
        .unwrap();

        assert_eq!(first.workspace_id, second.workspace_id);
        assert_ne!(first.actor, second.actor);
        assert_ne!(first.run_id, second.run_id);
    }

    #[test]
    fn metadata_effect_requires_an_actual_explicit_change() {
        let root = tempfile::tempdir().unwrap();
        let error = WorkspaceEffect::new(
            authority(root.path()),
            WorkspaceEffectOperation::SetMetadata {
                path: "script.sh".into(),
                expected_file_digest: Some("sha256:before".into()),
                unix_mode: None,
            },
        )
        .expect_err("metadata effect without a metadata change must fail");
        assert!(error.contains("unix_mode"));
    }

    #[test]
    fn patch_requires_a_fresh_precondition() {
        let root = tempfile::tempdir().unwrap();
        let error = WorkspaceEffect::from_rlm_tool(
            authority(root.path()),
            "edit",
            &json!({
                "path": "docs/guide.md",
                "old_string": "old",
                "new_string": "new",
            }),
        )
        .expect_err("patch without a digest must fail");
        assert!(error.contains("expected_file_digest"));
    }

    #[test]
    fn nested_write_parent_is_an_explicit_effect_boundary() {
        let root = tempfile::tempdir().unwrap();
        let error = require_existing_parent(root.path(), "new-dir/file.txt")
            .expect_err("a write may not create an undeclared directory");
        assert!(error.contains("parent_mkdir_required"));
    }

    #[test]
    fn stat_of_a_missing_path_is_an_explicit_negative_result() {
        let root = tempfile::tempdir().unwrap();
        let outcome = execute_stat(root.path(), "missing.txt").expect("stat");
        assert_eq!(outcome.output.expect("stat output")["exists"], false);
    }

    #[test]
    fn metadata_receipt_keeps_content_digest_and_before_after_metadata() {
        let root = tempfile::tempdir().unwrap();
        let effect = WorkspaceEffect::new(
            authority(root.path()),
            WorkspaceEffectOperation::SetMetadata {
                path: "script.sh".into(),
                expected_file_digest: Some("before".into()),
                unix_mode: Some(0o755),
            },
        )
        .expect("effect");
        let digest = "content-digest".to_owned();
        let receipt = published_receipt(
            &effect,
            WorkspacePublishedOutcome {
                pre_digest: Some(digest.clone()),
                post_digest: Some(digest.clone()),
                output: Some(json!({
                    "content_digest": digest,
                    "before": {"mode": 0o644},
                    "after": {"mode": 0o755},
                })),
                ..WorkspacePublishedOutcome::default()
            },
        );
        assert_eq!(receipt.pre_digest.as_deref(), Some("content-digest"));
        assert_eq!(receipt.post_digest.as_deref(), Some("content-digest"));
        assert_eq!(receipt.output.as_ref().unwrap()["before"]["mode"], 0o644);
        assert_eq!(receipt.output.as_ref().unwrap()["after"]["mode"], 0o755);
    }

    #[test]
    fn deserialized_effect_with_a_forged_write_set_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let effect = WorkspaceEffect::new(
            authority(root.path()),
            WorkspaceEffectOperation::Write {
                path: "one.txt".into(),
                content: "one".into(),
                expected_file_digest: None,
            },
        )
        .unwrap();
        let mut encoded = serde_json::to_value(effect).unwrap();
        encoded["declared_write_set"] = json!(["two.txt"]);
        let forged: WorkspaceEffect = serde_json::from_value(encoded).unwrap();
        assert!(forged.verify_integrity().is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refused_task_scoped_effect_has_governance_and_task_ledger_receipts(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("workspace-effect-{}", Uuid::new_v4())).await;
        let root = tempfile::tempdir().expect("workspace");
        let authority = WorkspaceEffectAuthority::for_workspace(
            company_id,
            task_id,
            None,
            "worker:test",
            root.path(),
        )
        .expect("authority");
        let effect = WorkspaceEffect::new(
            authority,
            WorkspaceEffectOperation::Write {
                path: "not-yet-created/file.txt".into(),
                content: "content".into(),
                expected_file_digest: None,
            },
        )
        .expect("effect");

        let receipt = execute_workspace_effect(&pool, root.path(), &effect).await;
        assert_eq!(receipt.status, WorkspaceEffectStatus::Refused);
        assert!(receipt.receipt_persisted);
        let task_payload: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("task refusal receipt");
        assert_eq!(task_payload.0["reason"], "workspace_effect_refused");
        assert_eq!(task_payload.0["effectId"], effect.effect_id.to_string());
        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM governance_events WHERE company_id=$1 AND subject_type='workspace_effect' AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(effect.effect_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("governance receipt origin");
        assert_eq!(origin, "system");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn persisted_receipt_recovers_a_workspace_effect_without_republishing(pool: PgPool) {
        let (company_id, task_id) = seed_task(
            &pool,
            &format!("workspace-effect-recovery-{}", Uuid::new_v4()),
        )
        .await;
        let root = tempfile::tempdir().expect("workspace");
        let path = root.path().join("document.txt");
        fs::write(&path, "before\n").expect("seed workspace file");
        let expected_file_digest = hsm_hashline::file_digest(b"before\n");
        let authority = WorkspaceEffectAuthority::for_workspace(
            company_id,
            task_id,
            None,
            "worker:test",
            root.path(),
        )
        .expect("authority");
        let effect = WorkspaceEffect::new(
            authority,
            WorkspaceEffectOperation::Write {
                path: "document.txt".into(),
                content: "after\n".into(),
                expected_file_digest: Some(expected_file_digest),
            },
        )
        .expect("effect");

        let first = execute_workspace_effect(&pool, root.path(), &effect).await;
        assert_eq!(first.status, WorkspaceEffectStatus::Published);
        assert!(first.receipt_persisted);
        let first_event_id = first.receipt_event_id.expect("first receipt event");

        // A scheduler crash after this governance receipt, but before its
        // task-event evidence/checkpoint transaction, re-enters the same
        // deterministic effect.  It must reuse the receipt rather than try
        // the write against the now-stale expected digest.
        let recovered = execute_workspace_effect(&pool, root.path(), &effect).await;
        assert_eq!(recovered.status, WorkspaceEffectStatus::Published);
        assert_eq!(recovered.receipt_event_id, Some(first_event_id));
        assert_eq!(recovered.receipt_digest, first.receipt_digest);
        assert_eq!(
            fs::read_to_string(&path).expect("published file"),
            "after\n"
        );

        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events \
             WHERE company_id=$1 AND subject_type='workspace_effect' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(effect.effect_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(
            receipt_count, 1,
            "recovery must not append a second receipt"
        );
    }
}
