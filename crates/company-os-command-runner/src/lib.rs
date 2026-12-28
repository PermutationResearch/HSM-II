//! Canonical command admission, execution, and receipt generation.
//!
//! This crate is the operational command plane. It deliberately does not own
//! agent-turn lifecycle or terminal success; [`hsm_agent_runtime::RuntimeSession`]
//! remains the authority for those concerns. A command is one governed
//! operation inside (or alongside) a runtime turn.
//!
//! The runner also does not own receipts or approvals. Those contracts live in
//! [`company_os_core::command_ledger`]; the runner composes a [`CommandLedger`]
//! implementation (in-memory for tests, files for an unconfigured local
//! checkout, the Company OS Postgres ledger when the host is configured).

use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use company_os_core::command_ledger::settle_held_claim;
pub use company_os_core::command_ledger::{
    Admission, AdmissionRequest, ApprovalEvidence, CommandCost, CommandReceipt, CommandStatus,
};
pub use company_os_core::command_registry::COMMAND_EXECUTION_RECEIPT_SCHEMA as COMMAND_RECEIPT_SCHEMA;
use company_os_core::command_registry::{
    ApprovalClass, Authority, CommandRegistry, ExecutionOperation, IdempotencyMode,
    MigrationStatus, RetryStrategy, SideEffect, StdioMode, TimeoutPolicy,
};
#[cfg(test)]
use company_os_core::command_registry::{IdempotencyPolicy, RetryPolicy};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const TRANSIENT_EXIT_STATUS: i32 = 75;

#[derive(Clone, Debug)]
pub struct CommandContext {
    pub surface: String,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// Acting principal as reported by the surface. It can only make refusal
    /// stricter (self-approval), never mint authority.
    pub actor: Option<String>,
    /// A reference to an approvals-ledger row. The ledger decides whether it is
    /// live authority for this exact command input.
    pub approval_reference: Option<Uuid>,
    pub idempotency_key: Option<String>,
}

impl CommandContext {
    /// The safe context for a local compatibility wrapper.
    pub fn for_cli() -> Self {
        Self {
            surface: "cli".into(),
            task_id: None,
            run_id: None,
            company_id: None,
            actor: None,
            approval_reference: None,
            idempotency_key: None,
        }
    }

    #[cfg(test)]
    fn test_default() -> Self {
        Self::for_cli()
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedCommand {
    pub legacy_path: String,
    pub typed_target: String,
    pub operation: ExecutionOperation,
}

#[derive(Clone, Debug)]
pub struct CommandTarget {
    pub typed_target: PathBuf,
    pub argv: Vec<String>,
    pub stdio: StdioMode,
}

/// A target whose executable has been resolved. Building happens in
/// [`CommandExecutor::prepare`] under the operation's timeout before the
/// executable attempt is started.
#[derive(Clone, Debug)]
pub struct PreparedCommand {
    pub program: PathBuf,
    pub argv: Vec<String>,
    pub stdio: StdioMode,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_digest: Option<String>,
    pub streamed: bool,
    pub exit_status: Option<i32>,
    pub timed_out: bool,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    /// Evidence emitted by the trusted executor for this attempt. The runner
    /// aggregates it across retries; it never infers business side effects
    /// from a declared policy or invents a cost when the executor did not
    /// observe one.
    pub observed_side_effects: Vec<SideEffect>,
    pub cost: Option<CommandCost>,
}

impl CommandOutput {
    #[cfg(test)]
    fn exit(status: i32, stdout: &[u8], stderr: &[u8]) -> Self {
        Self {
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
            stdout_digest: None,
            streamed: false,
            exit_status: Some(status),
            timed_out: false,
            stdout_truncated: false,
            stderr_truncated: false,
            observed_side_effects: Vec::new(),
            cost: None,
        }
    }

    /// Attach trusted executor evidence to one attempt.
    #[cfg(test)]
    fn with_evidence(
        mut self,
        observed_side_effects: Vec<SideEffect>,
        cost: Option<CommandCost>,
    ) -> Self {
        self.observed_side_effects = observed_side_effects;
        self.cost = cost;
        self
    }
}

pub trait CommandExecutor {
    /// Resolve (and if necessary build) the executable under the registry
    /// timeout. Failures here are unambiguous: nothing has run yet.
    fn prepare(&self, target: &CommandTarget, timeout: Duration) -> Result<PreparedCommand>;
    /// Run the prepared executable under the registry timeout.
    fn execute(&self, prepared: &PreparedCommand, timeout: Duration) -> Result<CommandOutput>;
}

/// The durable authority the runner composes. Mirrors the shape of
/// `ToolExecutionJournal`: settle admission before executing, then record the
/// exact result.
pub trait CommandLedger {
    fn admit(&self, request: &AdmissionRequest) -> Result<Admission>;
    fn record(&self, receipt: &CommandReceipt, company_id: Option<Uuid>) -> Result<()>;
}

pub struct CommandResult {
    pub output: CommandOutput,
    pub receipt: CommandReceipt,
}

pub struct CommandRunner<E, L> {
    executor: E,
    ledger: L,
}

impl<E, L> CommandRunner<E, L>
where
    E: CommandExecutor,
    L: CommandLedger,
{
    pub fn new(executor: E, ledger: L) -> Self {
        Self { executor, ledger }
    }

    /// Execute one already-resolved typed operation.
    ///
    /// Policy refusal is returned as a normal `CommandResult` so the refusal
    /// itself is receipted. Infrastructure failures (for example, inability
    /// to record that receipt) remain `Err` and must not be presented as a
    /// successful command.
    #[allow(
        clippy::excessive_nesting,
        reason = "typed command execution and retry state machine"
    )]
    pub fn run_resolved(
        &self,
        resolved: ResolvedCommand,
        args: Vec<String>,
        context: CommandContext,
    ) -> Result<CommandResult> {
        let started_at = Utc::now();
        let stopwatch = Instant::now();
        let execution_id = Uuid::new_v4();
        let operation = &resolved.operation;
        let input_digest = digest_json(&json!({
            "operation": operation.id,
            "version": operation.version,
            "argv": args,
        }))?;
        let idempotency_key_digest = match operation.idempotency.mode {
            IdempotencyMode::Inherent => Some(input_digest.clone()),
            IdempotencyMode::Keyed => context.idempotency_key.as_deref().map(digest_text),
            IdempotencyMode::NonIdempotent
            | IdempotencyMode::Delegated
            | IdempotencyMode::NotApplicable => None,
        };
        let mut receipt = CommandReceipt {
            schema: operation.receipt_schema.clone(),
            execution_id,
            command_id: operation.id.clone(),
            command_version: operation.version.clone(),
            legacy_path: resolved.legacy_path.clone(),
            task_id: context.task_id,
            run_id: context.run_id,
            surface: context.surface.clone(),
            authority: operation.authority,
            input_digest: input_digest.clone(),
            idempotency_key_digest: idempotency_key_digest.clone(),
            approval_id: None,
            started_at,
            duration_ms: 0,
            attempts: 0,
            status: CommandStatus::Refused,
            exit_status: None,
            declared_side_effects: operation.side_effects.clone(),
            observed_side_effects: Vec::new(),
            cost: None,
            result_digest: None,
            stdout_truncated: false,
            stderr_truncated: false,
            error: None,
        };

        if let Some(reason) = policy_refusal(operation, &context) {
            receipt.error = Some(reason);
            return self.finish(receipt, empty_output(), stopwatch, context.company_id);
        }

        let timeout = match operation.timeout {
            TimeoutPolicy::Fixed { seconds } => Duration::from_secs(seconds),
            TimeoutPolicy::Delegated | TimeoutPolicy::NotApplicable => {
                unreachable!("delegated timeout is rejected before execution")
            }
        };
        let requires_approval = !matches!(
            operation.approval_class,
            ApprovalClass::None | ApprovalClass::NotApplicable
        );
        let admission = self.ledger.admit(&AdmissionRequest {
            execution_id,
            command_id: operation.id.clone(),
            command_version: operation.version.clone(),
            input_digest: input_digest.clone(),
            company_id: context.company_id,
            actor: context.actor.clone(),
            idempotency_key_digest: (operation.idempotency.mode == IdempotencyMode::Keyed)
                .then(|| idempotency_key_digest.clone())
                .flatten(),
            approval_reference: requires_approval
                .then_some(context.approval_reference)
                .flatten(),
        })?;
        match admission {
            Admission::Execute { approval } => {
                receipt.approval_id = approval.map(|evidence| evidence.approval_id);
            }
            Admission::Replay(previous) => {
                receipt.status = CommandStatus::Replayed;
                receipt.result_digest = previous.result_digest;
                receipt.error = Some(format!(
                    "completed receipt {} already exists for this idempotency key",
                    previous.execution_id
                ));
                return self.finish(receipt, empty_output(), stopwatch, context.company_id);
            }
            Admission::Reconcile {
                execution_id: holder,
                reason,
            } => {
                receipt.status = CommandStatus::ReconciliationRequired;
                receipt.error = Some(format!("{reason} (holder {holder})"));
                return self.finish(receipt, empty_output(), stopwatch, context.company_id);
            }
            Admission::Refuse(reason) => {
                receipt.error = Some(reason);
                return self.finish(receipt, empty_output(), stopwatch, context.company_id);
            }
        }

        let target = CommandTarget {
            typed_target: PathBuf::from(&resolved.typed_target),
            argv: operation.argv.iter().cloned().chain(args).collect(),
            stdio: operation.stdio,
        };
        let prepared = match self.executor.prepare(&target, timeout) {
            Ok(prepared) => prepared,
            Err(error) => {
                receipt.status = if error.downcast_ref::<CommandPreparationTimedOut>().is_some() {
                    CommandStatus::TimedOut
                } else {
                    CommandStatus::Failed
                };
                receipt.error = Some(if receipt.status == CommandStatus::TimedOut {
                    format!(
                        "typed command target preparation exceeded its registry timeout: {error}"
                    )
                } else {
                    format!("typed command target could not be prepared: {error}")
                });
                return self.finish(receipt, empty_output(), stopwatch, context.company_id);
            }
        };

        // Keep the start timestamp tied to the actual executable process, but
        // the same registry deadline also bounds preparation/build work so a
        // cargo process cannot outlive the command's policy.
        receipt.started_at = Utc::now();
        let stopwatch = Instant::now();
        let max_attempts = operation.retry_policy.max_attempts.max(1);
        let mut attempts = 0;
        let mut final_output = empty_output();
        let mut status = CommandStatus::Failed;
        let mut error = None;
        let mut cost_is_consistent = true;

        while attempts < max_attempts {
            attempts += 1;
            match self.executor.execute(&prepared, timeout) {
                Ok(output) => {
                    accumulate_executor_evidence(&mut receipt, &output, &mut cost_is_consistent);
                    let retryable =
                        output.exit_status == Some(TRANSIENT_EXIT_STATUS) && !output.timed_out;
                    if output.timed_out {
                        status = CommandStatus::TimedOut;
                        error = Some("command exceeded its registry timeout".into());
                        final_output = output;
                        break;
                    }
                    if output.exit_status == Some(0) {
                        status = CommandStatus::Succeeded;
                        final_output = output;
                        break;
                    }
                    final_output = output;
                    status = CommandStatus::Failed;
                    error = Some(match final_output.exit_status {
                        Some(code) => format!("typed command exited with status {code}"),
                        None => "typed command did not report an exit status".into(),
                    });
                    if !(retryable && attempts < max_attempts) {
                        break;
                    }
                    thread::sleep(retry_delay(operation.retry_policy.strategy, attempts));
                }
                Err(invocation_error) => {
                    status = if operation
                        .side_effects
                        .iter()
                        .any(|effect| *effect != SideEffect::None)
                    {
                        CommandStatus::ReconciliationRequired
                    } else {
                        CommandStatus::Failed
                    };
                    error = Some(if status == CommandStatus::ReconciliationRequired {
                        format!(
                            "typed command outcome is ambiguous after executor failure: {invocation_error}"
                        )
                    } else {
                        invocation_error.to_string()
                    });
                    break;
                }
            }
        }

        receipt.attempts = attempts;
        receipt.status = status;
        receipt.exit_status = final_output.exit_status;
        receipt.result_digest = final_output
            .stdout_digest
            .clone()
            .or_else(|| (!final_output.streamed).then(|| digest_bytes(&final_output.stdout)));
        receipt.stdout_truncated = final_output.stdout_truncated;
        receipt.stderr_truncated = final_output.stderr_truncated;
        receipt.error = error;
        self.finish(receipt, final_output, stopwatch, context.company_id)
    }

    fn finish(
        &self,
        mut receipt: CommandReceipt,
        output: CommandOutput,
        stopwatch: Instant,
        company_id: Option<Uuid>,
    ) -> Result<CommandResult> {
        receipt.duration_ms = stopwatch.elapsed().as_millis() as u64;
        self.ledger.record(&receipt, company_id).with_context(|| {
            format!(
                "command {} reached {} but its receipt could not be recorded; reconciliation is required for execution {}",
                receipt.command_id,
                receipt.status.as_str(),
                receipt.execution_id
            )
        })?;
        Ok(CommandResult { output, receipt })
    }
}

pub fn resolve_operation(
    registry: &CommandRegistry,
    operation_id: &str,
) -> Result<ResolvedCommand> {
    let (command, operation) = registry
        .resolve_execution(operation_id)
        .ok_or_else(|| anyhow!("unknown typed command operation: {operation_id}"))?;
    if command.migration.status != MigrationStatus::TypedImplementation {
        bail!(
            "typed command operation {operation_id} is not migrated: {:?}",
            command.migration.status
        );
    }
    let typed_target = command
        .migration
        .typed_target
        .clone()
        .ok_or_else(|| anyhow!("typed command operation {operation_id} has no typed target"))?;
    Ok(ResolvedCommand {
        legacy_path: command.path.clone(),
        typed_target,
        operation: operation.clone(),
    })
}

pub fn resolve_legacy_invocation(
    registry: &CommandRegistry,
    legacy_path: &str,
    args: &[String],
) -> Result<(ResolvedCommand, Vec<String>)> {
    let operation_name = args
        .first()
        .ok_or_else(|| anyhow!("a compatibility command requires an operation argument"))?;
    let command = registry
        .commands
        .iter()
        .find(|command| command.path == legacy_path)
        .ok_or_else(|| anyhow!("unknown compatibility command path: {legacy_path}"))?;
    let operation = command
        .execution
        .iter()
        .find(|operation| operation.argv.last() == Some(operation_name))
        .ok_or_else(|| {
            anyhow!("compatibility path {legacy_path} has no typed operation for {operation_name}")
        })?;
    let resolved = resolve_operation(registry, &operation.id)?;
    // `run_resolved` owns the registry-declared argv prefix. Returning only
    // the compatibility arguments here prevents a legacy path from being
    // prefixed twice.
    Ok((resolved, args.iter().skip(1).cloned().collect()))
}

fn policy_refusal(operation: &ExecutionOperation, context: &CommandContext) -> Option<String> {
    if operation.receipt_schema.trim().is_empty()
        || operation.receipt_schema == "none"
        || operation.receipt_schema != COMMAND_RECEIPT_SCHEMA
    {
        return Some("executable command requires a receipt schema".into());
    }
    if matches!(
        operation.timeout,
        TimeoutPolicy::Delegated | TimeoutPolicy::NotApplicable
    ) {
        return Some("executable command requires an explicit timeout".into());
    }
    if operation.retry_policy.max_attempts == 0
        || !matches!(
            operation.retry_policy.strategy,
            RetryStrategy::None | RetryStrategy::BoundedFixed | RetryStrategy::BoundedExponential
        )
    {
        return Some("executable command requires a bounded retry policy".into());
    }
    if operation.retry_policy.strategy == RetryStrategy::None
        && operation.retry_policy.max_attempts != 1
    {
        return Some("retry strategy `none` requires max_attempts=1".into());
    }
    if matches!(
        operation.idempotency.mode,
        IdempotencyMode::Delegated | IdempotencyMode::NotApplicable
    ) {
        return Some("executable command requires explicit idempotency".into());
    }
    if operation.idempotency.mode == IdempotencyMode::Keyed
        && context.idempotency_key.as_deref().is_none_or(str::is_empty)
    {
        return Some("keyed command requires a caller-provided idempotency key".into());
    }
    if operation.idempotency.mode == IdempotencyMode::NonIdempotent
        && operation.retry_policy.strategy != RetryStrategy::None
    {
        return Some("non-idempotent command cannot enable retries".into());
    }
    if operation.authority == Authority::Delegated {
        return Some("executable command cannot delegate authority".into());
    }
    if !matches!(
        operation.approval_class,
        ApprovalClass::None | ApprovalClass::NotApplicable
    ) && context.approval_reference.is_none()
    {
        return Some("command approval is required and no approval reference was supplied".into());
    }
    None
}

fn retry_delay(strategy: RetryStrategy, attempt: u32) -> Duration {
    match strategy {
        RetryStrategy::BoundedFixed => Duration::from_millis(10),
        RetryStrategy::BoundedExponential => Duration::from_millis(
            10u64.saturating_mul(2u64.saturating_pow(attempt.saturating_sub(1))),
        )
        .min(Duration::from_secs(1)),
        _ => Duration::ZERO,
    }
}

fn empty_output() -> CommandOutput {
    CommandOutput {
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_digest: None,
        streamed: false,
        exit_status: None,
        timed_out: false,
        stdout_truncated: false,
        stderr_truncated: false,
        observed_side_effects: Vec::new(),
        cost: None,
    }
}

fn accumulate_executor_evidence(
    receipt: &mut CommandReceipt,
    output: &CommandOutput,
    cost_is_consistent: &mut bool,
) {
    for effect in &output.observed_side_effects {
        if !receipt.observed_side_effects.contains(effect) {
            receipt.observed_side_effects.push(*effect);
        }
    }

    if !*cost_is_consistent {
        return;
    }
    match (&mut receipt.cost, &output.cost) {
        (None, None) | (Some(_), None) => {}
        (None, Some(next)) => receipt.cost = Some(next.clone()),
        (Some(previous), Some(next)) if previous.unit == next.unit => {
            previous.amount_microunits = previous
                .amount_microunits
                .saturating_add(next.amount_microunits);
        }
        // A receipt cannot truthfully represent two incompatible cost units
        // in its single cost field. Keep the absence explicit rather than
        // choosing one and reporting a misleading total.
        (Some(_), Some(_)) => {
            receipt.cost = None;
            *cost_is_consistent = false;
        }
    }
}

fn digest_json(value: &Value) -> Result<String> {
    Ok(digest_bytes(&serde_json::to_vec(value)?))
}

fn digest_text(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn digest_bytes(value: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(value))
}

/// Shared claim/replay logic for ledgers that hold claims in process or on a
/// filesystem. The decision itself is `company_os_core::command_ledger::settle_held_claim`,
/// the same one the Postgres ledger applies inside its transaction.
fn settle_local_claim(
    request: &AdmissionRequest,
    holder: Option<(Uuid, String)>,
    receipt_for: impl Fn(Uuid) -> Option<CommandReceipt>,
) -> Option<Admission> {
    let (holder, held_input) = holder?;
    let receipt = (held_input == request.input_digest)
        .then(|| receipt_for(holder))
        .flatten();
    Some(settle_held_claim(request, holder, &held_input, receipt))
}

fn claim_key(request: &AdmissionRequest, key_digest: &str) -> String {
    format!(
        "{}:{}@{}:{}",
        request
            .company_id
            .map(|company_id| company_id.to_string())
            .unwrap_or_else(|| "local".into()),
        request.command_id,
        request.command_version,
        key_digest
    )
}

/// In-process ledger. Approvals are refused unless a test registers them.
#[derive(Clone, Default)]
pub struct MemoryLedger {
    inner: Arc<Mutex<MemoryLedgerState>>,
}

#[derive(Default)]
struct MemoryLedgerState {
    receipts: Vec<CommandReceipt>,
    claims: BTreeMap<String, (Uuid, String)>,
    approvals: HashMap<Uuid, (String, String)>,
}

impl MemoryLedger {
    #[cfg(test)]
    fn receipts(&self) -> Vec<CommandReceipt> {
        self.inner
            .lock()
            .expect("ledger mutex is not poisoned")
            .receipts
            .clone()
    }

    /// Register an approved one-shot grant bound to an exact input digest.
    pub fn approve(&self, approval_id: Uuid, input_digest: &str, decided_by: &str) {
        self.inner
            .lock()
            .expect("ledger mutex is not poisoned")
            .approvals
            .insert(
                approval_id,
                (input_digest.to_owned(), decided_by.to_owned()),
            );
    }
}

impl CommandLedger for MemoryLedger {
    fn admit(&self, request: &AdmissionRequest) -> Result<Admission> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| anyhow!("ledger mutex is poisoned"))?;

        // Match the Postgres ledger: an existing keyed claim settles before
        // approval validation. A replay carries the original approval
        // reference for auditability, but that one-shot grant is already
        // consumed and must not block a safe replay.
        if let Some(key_digest) = request.idempotency_key_digest.as_deref() {
            let key = claim_key(request, key_digest);
            let holder = state.claims.get(&key).cloned();
            if let Some(outcome) = settle_local_claim(request, holder, |holder| {
                state
                    .receipts
                    .iter()
                    .find(|receipt| receipt.execution_id == holder)
                    .cloned()
            }) {
                return Ok(outcome);
            }
        }

        let approval = match request.approval_reference {
            None => None,
            Some(approval_id) => match state.approvals.get(&approval_id) {
                Some((input, decided_by)) if *input == request.input_digest => {
                    // Without an actor the approver could be the caller itself.
                    let Some(actor) = request
                        .actor
                        .as_deref()
                        .filter(|actor| !actor.trim().is_empty())
                    else {
                        return Ok(Admission::Refuse(format!(
                            "approval {approval_id} requires an acting principal so a separate approver can be verified"
                        )));
                    };
                    if actor.trim().eq_ignore_ascii_case(decided_by.trim()) {
                        return Ok(Admission::Refuse(format!(
                            "approval {approval_id} was decided by the acting principal; a separate approver is required"
                        )));
                    }
                    Some(ApprovalEvidence {
                        approval_id,
                        decided_by: decided_by.clone(),
                    })
                }
                _ => {
                    return Ok(Admission::Refuse(format!(
                        "approval {approval_id} is not a live approved grant for this exact command input"
                    )))
                }
            },
        };
        if let Some(key_digest) = request.idempotency_key_digest.as_deref() {
            state.claims.insert(
                claim_key(request, key_digest),
                (request.execution_id, request.input_digest.clone()),
            );
        }
        if let Some(evidence) = &approval {
            state.approvals.remove(&evidence.approval_id);
        }
        Ok(Admission::Execute { approval })
    }

    fn record(&self, receipt: &CommandReceipt, _company_id: Option<Uuid>) -> Result<()> {
        self.inner
            .lock()
            .map_err(|_| anyhow!("ledger mutex is poisoned"))?
            .receipts
            .push(receipt.clone());
        Ok(())
    }
}

/// Filesystem ledger for an unconfigured local checkout. Claims are atomic
/// through `O_EXCL` file creation. There is no local approvals ledger, so
/// approval-gated operations are refused.
pub struct FileLedger {
    root: PathBuf,
}

#[derive(Deserialize, serde::Serialize)]
struct FileClaim {
    execution_id: Uuid,
    input_digest: String,
}

impl FileLedger {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("claims"))
            .with_context(|| format!("create command receipt directory {}", root.display()))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn claim_path(&self, request: &AdmissionRequest, key_digest: &str) -> PathBuf {
        self.root.join("claims").join(format!(
            "{}.json",
            digest_text(&claim_key(request, key_digest))
        ))
    }

    fn receipt_path(&self, execution_id: Uuid) -> PathBuf {
        self.root.join(format!("{execution_id}.json"))
    }

    fn read_receipt(&self, execution_id: Uuid) -> Option<CommandReceipt> {
        let bytes = fs::read(self.receipt_path(execution_id)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

impl CommandLedger for FileLedger {
    fn admit(&self, request: &AdmissionRequest) -> Result<Admission> {
        if let Some(approval_id) = request.approval_reference {
            return Ok(Admission::Refuse(format!(
                "approval {approval_id} cannot be verified: the local file ledger has no approvals authority; configure the Company OS database"
            )));
        }
        let Some(key_digest) = request.idempotency_key_digest.as_deref() else {
            return Ok(Admission::Execute { approval: None });
        };
        let path = self.claim_path(request, key_digest);
        let claim = FileClaim {
            execution_id: request.execution_id,
            input_digest: request.input_digest.clone(),
        };
        match OpenOptions::new().create_new(true).write(true).open(&path) {
            Ok(mut file) => {
                file.write_all(&serde_json::to_vec_pretty(&claim)?)?;
                file.sync_all()?;
                Ok(Admission::Execute { approval: None })
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let bytes = fs::read(&path)
                    .with_context(|| format!("read command claim {}", path.display()))?;
                let held: FileClaim = serde_json::from_slice(&bytes)
                    .with_context(|| format!("parse command claim {}", path.display()))?;
                Ok(settle_local_claim(
                    request,
                    Some((held.execution_id, held.input_digest)),
                    |holder| self.read_receipt(holder),
                )
                .expect("a held claim always settles"))
            }
            Err(error) => {
                Err(error).with_context(|| format!("create command claim {}", path.display()))
            }
        }
    }

    fn record(&self, receipt: &CommandReceipt, _company_id: Option<Uuid>) -> Result<()> {
        let destination = self.receipt_path(receipt.execution_id);
        let temporary = self.root.join(format!(".{}.tmp", receipt.execution_id));
        let bytes = serde_json::to_vec_pretty(receipt)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .with_context(|| format!("create temporary command receipt {}", temporary.display()))?;
        file.write_all(&bytes)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &destination).with_context(|| {
            format!(
                "publish command receipt {} as {}",
                temporary.display(),
                destination.display()
            )
        })?;
        Ok(())
    }
}

/// The Company OS Postgres ledger. Admission and receipts go through
/// `company_os_core::command_ledger`, which reads and consumes approvals from
/// the existing `company_approval_requests` ledger.
pub struct PostgresLedger {
    pool: sqlx::PgPool,
    runtime: LedgerRuntime,
}

enum LedgerRuntime {
    /// A standalone process (the CLI) owns its runtime.
    Owned(tokio::runtime::Runtime),
    /// A host already inside tokio lends its handle. The runner is
    /// synchronous, so the host must call it from `spawn_blocking`; the pool
    /// stays bound to the host's reactor.
    Shared(tokio::runtime::Handle),
}

impl LedgerRuntime {
    fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        match self {
            Self::Owned(runtime) => runtime.block_on(future),
            Self::Shared(handle) => handle.block_on(future),
        }
    }
}

impl PostgresLedger {
    /// Own a runtime for a pool created outside any tokio context.
    pub fn new(pool: sqlx::PgPool) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("build ledger runtime")?;
        Ok(Self {
            pool,
            runtime: LedgerRuntime::Owned(runtime),
        })
    }

    /// Borrow a host's runtime. Use this from an async host (HTTP handler,
    /// worker loop, MCP transport) and run the runner inside
    /// `tokio::task::spawn_blocking`, where `Handle::block_on` is permitted.
    pub fn with_handle(pool: sqlx::PgPool, handle: tokio::runtime::Handle) -> Self {
        Self {
            pool,
            runtime: LedgerRuntime::Shared(handle),
        }
    }

    /// Resolve the ledger this process should record into, if any.
    ///
    /// Two rules, in order. An explicit `HSM_COMMAND_LEDGER_DATABASE_URL` wins:
    /// a command's own operand — the database a backup reads, say — must never
    /// decide where its receipt is recorded, and those two happen to share the
    /// runtime lane variable. Otherwise the Company OS runtime lane is used,
    /// but only when the host configured the whole role-separated lane set; a
    /// partial set means this environment is not a ledger, not that it is a
    /// broken one. Migrations are never applied here: an unmigrated ledger
    /// fails closed on the first write.
    pub fn connect_configured() -> Result<Option<Self>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("build ledger runtime")?;
        if let Some(url) = env::var("HSM_COMMAND_LEDGER_DATABASE_URL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            let pool = runtime
                .block_on(
                    sqlx::postgres::PgPoolOptions::new()
                        .max_connections(2)
                        .connect(&url),
                )
                .context("connect the configured command ledger (URL redacted)")?;
            return Ok(Some(Self {
                pool,
                runtime: LedgerRuntime::Owned(runtime),
            }));
        }
        if !company_os_core::database::all_lane_urls_configured() {
            return Ok(None);
        }
        let pool = runtime.block_on(
            company_os_core::database::connect_optional_with_migrations(false),
        )?;
        Ok(pool.map(|pool| Self {
            pool,
            runtime: LedgerRuntime::Owned(runtime),
        }))
    }
}

impl CommandLedger for PostgresLedger {
    fn admit(&self, request: &AdmissionRequest) -> Result<Admission> {
        self.runtime
            .block_on(company_os_core::command_ledger::admit_command_execution(
                &self.pool, request,
            ))
            .context("command ledger admission")
    }

    fn record(&self, receipt: &CommandReceipt, company_id: Option<Uuid>) -> Result<()> {
        self.runtime
            .block_on(company_os_core::command_ledger::record_command_receipt(
                &self.pool, receipt, company_id,
            ))
            .context("command ledger receipt")
    }
}

/// How a caller names the operation it wants.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OperationSelector {
    /// A stable semantic id such as `company_os.pack.validate`.
    Operation(String),
    /// A compatibility path plus its first argument, e.g.
    /// `scripts/company-os-pack` with args `["validate", ...]`.
    LegacyPath(String),
}

/// The one place every surface resolves and runs a registry operation.
///
/// The CLI, the HTTP API, the worker lane, and any MCP transport construct a
/// `Dispatcher` once and pass it an authenticated [`CommandContext`]. None of
/// them re-implement registry validation, resolution, or execution.
pub struct Dispatcher {
    root: PathBuf,
    registry: CommandRegistry,
}

fn runtime_blocking_registry_errors(errors: &[String]) -> Vec<&str> {
    errors
        .iter()
        .map(String::as_str)
        .filter(|error| {
            !(error.starts_with("unregistered inventory file: ")
                || (error.starts_with("inventory expected ")
                    && error.contains(" files but discovered ")))
        })
        .collect()
}

impl Dispatcher {
    /// Load and validate the checked-in registry under `root`.
    pub fn load(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        Self::load_registry(
            root.clone(),
            &root.join("config/company-os-command-registry.v1.json"),
        )
    }

    /// Load and validate an explicit registry file against `root`.
    pub fn load_registry(root: impl Into<PathBuf>, registry_path: &Path) -> Result<Self> {
        let root = root.into();
        let registry = CommandRegistry::load(registry_path)?;
        let report = registry.validate(&root);
        let blocking_errors = runtime_blocking_registry_errors(&report.errors);
        if !blocking_errors.is_empty() {
            bail!("command registry validation failed: {blocking_errors:#?}");
        }
        Ok(Self { root, registry })
    }

    pub fn registry(&self) -> &CommandRegistry {
        &self.registry
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a selector to a typed operation and the arguments to pass it.
    pub fn resolve(
        &self,
        selector: &OperationSelector,
        args: &[String],
    ) -> Result<(ResolvedCommand, Vec<String>)> {
        match selector {
            OperationSelector::Operation(id) => {
                Ok((resolve_operation(&self.registry, id)?, args.to_vec()))
            }
            OperationSelector::LegacyPath(path) => {
                resolve_legacy_invocation(&self.registry, path, args)
            }
        }
    }

    /// Resolve and execute with the process executor and the given ledger.
    /// Synchronous: async hosts call this inside `spawn_blocking`.
    pub fn dispatch<L: CommandLedger>(
        &self,
        ledger: L,
        selector: &OperationSelector,
        args: &[String],
        context: CommandContext,
    ) -> Result<CommandResult> {
        let (resolved, operation_args) = self.resolve(selector, args)?;
        CommandRunner::new(ProcessExecutor::new(&self.root), ledger).run_resolved(
            resolved,
            operation_args,
            context,
        )
    }
}

/// Governed process execution requires Unix process groups and cancellable pipes.
/// Other platforms fail before spawning a command.
pub struct ProcessExecutor {
    repository_root: PathBuf,
    cargo_program: String,
    target_dir: PathBuf,
}

#[derive(Debug)]
struct CommandPreparationTimedOut {
    manifest: PathBuf,
    timeout: Duration,
}

impl fmt::Display for CommandPreparationTimedOut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "cargo build for {} exceeded {:?}",
            self.manifest.display(),
            self.timeout
        )
    }
}

impl std::error::Error for CommandPreparationTimedOut {}

#[derive(Deserialize)]
struct CargoMessage {
    reason: String,
    #[serde(default)]
    manifest_path: Option<String>,
    #[serde(default)]
    executable: Option<String>,
    #[serde(default)]
    target: Option<CargoTarget>,
}

#[derive(Deserialize)]
struct CargoTarget {
    #[serde(default)]
    kind: Vec<String>,
}

/// Pick the binary artifact for `manifest` from `cargo --message-format=json`.
fn executable_from_cargo_messages(messages: &[u8], manifest: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for line in messages.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_slice::<CargoMessage>(line) else {
            continue;
        };
        if message.reason != "compiler-artifact" {
            continue;
        }
        let is_bin = message
            .target
            .as_ref()
            .is_some_and(|target| target.kind.iter().any(|kind| kind == "bin"));
        let same_manifest = message
            .manifest_path
            .as_deref()
            .is_some_and(|path| Path::new(path) == manifest);
        if let (true, true, Some(executable)) = (is_bin, same_manifest, message.executable) {
            candidates.push(PathBuf::from(executable));
        }
    }
    match candidates.as_slice() {
        [single] => Ok(single.clone()),
        [] => bail!(
            "cargo produced no binary artifact for {}",
            manifest.display()
        ),
        many => bail!(
            "cargo produced {} binary artifacts for {}; the typed target must name exactly one",
            many.len(),
            manifest.display()
        ),
    }
}

impl ProcessExecutor {
    pub fn new(repository_root: impl Into<PathBuf>) -> Self {
        let repository_root = repository_root.into();
        let target_dir = env::var_os("CARGO_TARGET_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .map(|dir| {
                if dir.is_absolute() {
                    dir
                } else {
                    repository_root.join(dir)
                }
            })
            .unwrap_or_else(|| repository_root.join("target"));
        Self {
            repository_root,
            cargo_program: std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()),
            target_dir,
        }
    }

    /// Where a successful build recorded `manifest`'s binary.
    fn executable_record(&self, manifest: &Path) -> PathBuf {
        let digest = Sha256::digest(manifest.as_os_str().as_encoded_bytes());
        self.target_dir
            .join("company-os-prepared")
            .join(format!("{digest:x}"))
    }

    fn remember_executable(&self, manifest: &Path, program: &Path) {
        let record = self.executable_record(manifest);
        let Some(parent) = record.parent() else {
            return;
        };
        let staged = parent.join(format!(".{}", Uuid::new_v4()));
        let written = fs::create_dir_all(parent)
            .and_then(|()| fs::write(&staged, program.as_os_str().as_encoded_bytes()))
            .and_then(|()| fs::rename(&staged, &record));
        if written.is_err() {
            let _ = fs::remove_file(&staged);
        }
    }

    /// The binary the last successful build produced for `manifest`, when it
    /// is newer than every input Cargo recorded for it (its dep-info: sources,
    /// build-script inputs, the migrations tree) plus the workspace lockfile,
    /// the manifests of the path crates it read, and the Cargo config.
    ///
    /// Every provider turn launches several typed commands. A no-op `cargo
    /// build` still fingerprints the whole graph and queues on the shared
    /// package-cache lock behind any other build on the host, which pushed
    /// agent startup past its handshake timeout. Anything missing, newer, or
    /// unreadable returns `None` and falls through to Cargo, which stays the
    /// authority on what a rebuild needs.
    fn fresh_executable(&self, manifest: &Path) -> Option<PathBuf> {
        if env::var_os("HSM_VERIFIED_MIGRATION_MANIFEST").is_some() {
            return None;
        }
        // Resolved, so a link cannot lead the runner outside the build cache.
        let program = PathBuf::from(fs::read_to_string(self.executable_record(manifest)).ok()?)
            .canonicalize()
            .ok()?;
        if !program.starts_with(self.target_dir.canonicalize().ok()?) {
            return None;
        }
        let binary = fs::metadata(&program).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if binary.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        if !binary.is_file() {
            return None;
        }
        let built = binary.modified().ok()?;
        let mut depinfo = program.clone().into_os_string();
        depinfo.push(".d");
        let depinfo = fs::read_to_string(depinfo).ok()?;
        // Escaped spaces would need Make-style unquoting; let Cargo decide.
        if depinfo.contains('\\') {
            return None;
        }
        let (_, recorded) = depinfo.split_once(':')?;
        let mut inputs: Vec<PathBuf> = recorded.split_whitespace().map(PathBuf::from).collect();
        if inputs.is_empty() {
            return None;
        }
        let root = self.repository_root.canonicalize().ok()?;
        let crates = root.join("crates");
        let manifests: Vec<PathBuf> = inputs
            .iter()
            .filter_map(|input| input.strip_prefix(&crates).ok()?.components().next())
            .map(|name| crates.join(name).join("Cargo.toml"))
            .collect();
        inputs.extend(manifests);
        inputs.push(root.join("Cargo.toml"));
        inputs.push(root.join("Cargo.lock"));
        let config = root.join(".cargo").join("config.toml");
        if config.exists() {
            inputs.push(config);
        }
        for input in &inputs {
            if fs::metadata(input).ok()?.modified().ok()? > built {
                return None;
            }
        }
        Some(program)
    }

    fn manifest_for(&self, typed_target: &Path) -> Result<PathBuf> {
        let target = if typed_target.is_absolute() {
            typed_target.to_path_buf()
        } else {
            self.repository_root.join(typed_target)
        };
        if !target.is_file() {
            bail!("typed command target does not exist: {}", target.display());
        }
        let mut directory = target
            .parent()
            .ok_or_else(|| anyhow!("typed command target has no parent directory"))?;
        loop {
            let manifest = directory.join("Cargo.toml");
            if manifest.is_file() {
                return manifest
                    .canonicalize()
                    .with_context(|| format!("canonicalize {}", manifest.display()));
            }
            directory = directory.parent().ok_or_else(|| {
                anyhow!("no Cargo.toml found for typed target {}", target.display())
            })?;
        }
    }
}

impl CommandExecutor for ProcessExecutor {
    fn prepare(&self, target: &CommandTarget, timeout: Duration) -> Result<PreparedCommand> {
        require_supported_process_platform()?;
        let manifest = self.manifest_for(&target.typed_target)?;
        if let Some(program) = self.fresh_executable(&manifest) {
            return Ok(PreparedCommand {
                program,
                argv: target.argv.clone(),
                stdio: target.stdio,
            });
        }
        let mut command = Command::new(&self.cargo_program);
        command
            .arg("build")
            .arg("--quiet")
            .arg("--message-format=json-render-diagnostics")
            .arg("--manifest-path")
            .arg(&manifest);
        let build = run_process(&mut command, timeout)
            .with_context(|| format!("spawn cargo build for {}", manifest.display()))?;
        if build.timed_out {
            return Err(anyhow!(CommandPreparationTimedOut { manifest, timeout }));
        }
        if build.exit_status != Some(0) {
            bail!(
                "cargo build failed for {}: {}",
                manifest.display(),
                String::from_utf8_lossy(&build.stderr).trim()
            );
        }
        let program = executable_from_cargo_messages(&build.stdout, &manifest)?;
        self.remember_executable(&manifest, &program);
        Ok(PreparedCommand {
            program,
            argv: target.argv.clone(),
            stdio: target.stdio,
        })
    }

    fn execute(&self, prepared: &PreparedCommand, timeout: Duration) -> Result<CommandOutput> {
        require_supported_process_platform()?;
        let mut command = Command::new(&prepared.program);
        command
            .args(&prepared.argv)
            .current_dir(&self.repository_root);
        match prepared.stdio {
            StdioMode::Captured => run_process(&mut command, timeout),
            StdioMode::Streaming => run_streaming_process(&mut command, timeout),
            StdioMode::Interactive => run_interactive_process(&mut command, timeout),
        }
        .with_context(|| format!("spawn typed command {}", prepared.program.display()))
    }
}

fn require_supported_process_platform() -> Result<()> {
    #[cfg(not(unix))]
    bail!("governed process execution requires Unix process groups and cancellable pipes");
    #[cfg(unix)]
    Ok(())
}

fn run_process(command: &mut Command, timeout: Duration) -> Result<CommandOutput> {
    configure_process_group(command);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Err(error) = configure_nonblocking_pipe(stdout.as_ref())
        .and_then(|_| configure_nonblocking_pipe(stderr.as_ref()))
    {
        terminate_process_group(&mut child);
        let _ = child.wait();
        return Err(error);
    }
    let stdout_reader = read_pipe_in_thread(stdout, stop.clone());
    let stderr_reader = read_pipe_in_thread(stderr, stop.clone());
    let (status, timed_out) = wait_for_process_and_pipes(
        &mut child,
        timeout,
        &stdout_reader,
        &stderr_reader,
        &stop,
        &mut [],
    )?;
    let stdout = stdout_reader
        .join()
        .map_err(|_| anyhow!("command stdout reader panicked"))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| anyhow!("command stderr reader panicked"))??;
    Ok(CommandOutput {
        stdout: stdout.bytes,
        stderr: stderr.bytes,
        stdout_digest: Some(stdout.digest),
        stdout_truncated: stdout.truncated,
        stderr_truncated: stderr.truncated,
        streamed: false,
        exit_status: status.code(),
        timed_out,
        observed_side_effects: Vec::new(),
        cost: None,
    })
}

fn run_streaming_process(command: &mut Command, timeout: Duration) -> Result<CommandOutput> {
    configure_process_group(command);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // Host stdout/stderr may themselves be pipes with a stalled consumer.
    // Owned forwarding processes isolate those blocking writes; the reader
    // threads write only to private nonblocking pipes and can always cancel.
    #[cfg(unix)]
    let mut forwarders = vec![
        OutputForwarder::spawn(false)?,
        OutputForwarder::spawn(true)?,
    ];
    #[cfg(not(unix))]
    let mut forwarders = Vec::new();
    let mut child = command.spawn()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Err(error) = configure_nonblocking_pipe(stdout.as_ref())
        .and_then(|_| configure_nonblocking_pipe(stderr.as_ref()))
    {
        terminate_process_group(&mut child);
        let _ = child.wait();
        return Err(error);
    }
    #[cfg(unix)]
    let stdout_writer = forwarders[0]
        .child
        .stdin
        .take()
        .expect("forwarder stdin is piped");
    #[cfg(unix)]
    let stderr_writer = forwarders[1]
        .child
        .stdin
        .take()
        .expect("forwarder stdin is piped");
    #[cfg(not(unix))]
    let stdout_writer = io::stdout();
    #[cfg(not(unix))]
    let stderr_writer = io::stderr();
    let stdout_reader = stream_pipe_in_thread(stdout, stdout_writer, stop.clone());
    let stderr_reader = stream_pipe_in_thread(stderr, stderr_writer, stop.clone());
    let completion = wait_for_process_and_pipes(
        &mut child,
        timeout,
        &stdout_reader,
        &stderr_reader,
        &stop,
        &mut forwarders,
    );
    // Join both readers even when one reports an error; no spawned writer may
    // outlive the completion seam exposed by CommandExecutor::execute.
    let stdout_result = stdout_reader.join();
    let stderr_result = stderr_reader.join();
    let (status, timed_out) = completion?;
    let stdout_digest =
        stdout_result.map_err(|_| anyhow!("command stdout streaming reader panicked"))??;
    stderr_result.map_err(|_| anyhow!("command stderr streaming reader panicked"))??;
    if !timed_out {
        for forwarder in &mut forwarders {
            let status = forwarder.child.wait()?;
            if !status.success() {
                bail!("command output forwarder failed: {status}");
            }
        }
    }
    Ok(CommandOutput {
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_digest: Some(stdout_digest),
        stdout_truncated: false,
        stderr_truncated: false,
        streamed: true,
        exit_status: status.code(),
        timed_out,
        observed_side_effects: Vec::new(),
        cost: None,
    })
}

/// A private process owns the potentially blocking host-descriptor write.
/// Its stdin is the only descriptor set nonblocking; global stdout/stderr
/// flags are never changed. RAII also reaps helpers on spawn/setup errors.
struct OutputForwarder {
    child: Child,
}

impl OutputForwarder {
    #[cfg(unix)]
    fn spawn(stderr: bool) -> Result<Self> {
        let mut command = Command::new("/bin/cat");
        command.stdin(Stdio::piped()).stderr(Stdio::null());
        if stderr {
            let descriptor = rustix::io::fcntl_dupfd_cloexec(rustix::stdio::stderr(), 0)?;
            command.stdout(Stdio::from(descriptor));
        } else {
            command.stdout(Stdio::inherit());
        }
        configure_process_group(&mut command);
        let forwarder = Self {
            child: command.spawn().context("spawn command output forwarder")?,
        };
        configure_nonblocking_pipe(forwarder.child.stdin.as_ref())?;
        Ok(forwarder)
    }
}

impl Drop for OutputForwarder {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            terminate_process_group(&mut self.child);
            let _ = self.child.wait();
        }
    }
}

// A direct child exiting does not close pipes inherited by descendants.
// Keep the deadline active until both readers reach EOF, and cancel reads on
// timeout even if a descendant escaped the original process group.
fn wait_for_process_and_pipes<A, B>(
    child: &mut Child,
    timeout: Duration,
    stdout: &thread::JoinHandle<A>,
    stderr: &thread::JoinHandle<B>,
    stop: &AtomicBool,
    forwarders: &mut [OutputForwarder],
) -> Result<(std::process::ExitStatus, bool)> {
    let started = Instant::now();
    let mut status = None;
    loop {
        if status.is_none() {
            status = match child.try_wait() {
                Ok(status) => status,
                Err(error) => {
                    terminate_process_group(child);
                    stop.store(true, Ordering::Release);
                    let _ = child.wait();
                    return Err(error.into());
                }
            };
        }
        let mut forwarders_finished = true;
        for forwarder in &mut *forwarders {
            match forwarder.child.try_wait() {
                Ok(Some(_)) => {}
                Ok(None) => forwarders_finished = false,
                Err(error) => {
                    stop.store(true, Ordering::Release);
                    terminate_process_group(child);
                    let _ = child.wait();
                    return Err(error.into());
                }
            }
        }
        if let Some(status) = status {
            if stdout.is_finished() && stderr.is_finished() && forwarders_finished {
                return Ok((status, false));
            }
        }
        if started.elapsed() >= timeout {
            stop.store(true, Ordering::Release);
            terminate_process_group(child);
            for forwarder in &mut *forwarders {
                terminate_process_group(&mut forwarder.child);
            }
            return Ok((
                match status {
                    Some(status) => status,
                    None => child.wait()?,
                },
                true,
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn configure_nonblocking_pipe<R: std::os::fd::AsFd>(pipe: Option<&R>) -> Result<()> {
    if let Some(pipe) = pipe {
        let flags = rustix::fs::fcntl_getfl(pipe)?;
        rustix::fs::fcntl_setfl(pipe, flags | rustix::fs::OFlags::NONBLOCK)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn configure_nonblocking_pipe<R>(_pipe: Option<&R>) -> Result<()> {
    Ok(())
}

/// Run a governed terminal command with the user's actual terminal attached.
///
/// The child still gets a private process group so registry timeouts can stop
/// its descendants. When stdin is a terminal, temporarily make that group the
/// foreground group so full-screen applications can read input and receive
/// terminal signals; restore both the caller's group and terminal settings
/// before the runner writes its receipt and returns.
fn run_interactive_process(command: &mut Command, timeout: Duration) -> Result<CommandOutput> {
    configure_process_group(command);
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(unix)]
    let terminal = capture_foreground_terminal()?;

    #[cfg(not(unix))]
    let terminal: Option<()> = None;

    let mut child = command.spawn()?;

    #[cfg(unix)]
    if let Some(terminal) = terminal.as_ref() {
        let child_group = child.id() as libc::pid_t;
        match set_foreground_terminal_group(terminal, child_group)
            .map_err(anyhow::Error::from)
            .context("give interactive command the foreground terminal")
        {
            Ok(()) => {}
            Err(error) => {
                terminate_process_group(&mut child);
                let _ = child.wait();
                let restore = restore_foreground_terminal(terminal);
                return match restore {
                    Ok(()) => Err(error),
                    Err(restore_error) => Err(error.context(format!(
                        "could not restore terminal after failed handoff: {restore_error}"
                    ))),
                };
            }
        }
    }

    let started = Instant::now();
    let child_result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok((status, false)),
            Ok(None) if started.elapsed() >= timeout => {
                terminate_process_group(&mut child);
                break child
                    .wait()
                    .map(|status| (status, true))
                    .context("wait for timed out interactive command");
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                terminate_process_group(&mut child);
                let _ = child.wait();
                break Err(error).context("wait for interactive command");
            }
        }
    };

    #[cfg(unix)]
    let terminal_restore_result = terminal
        .as_ref()
        .map(restore_foreground_terminal)
        .transpose();

    #[cfg(not(unix))]
    let terminal_restore_result: io::Result<Option<()>> = Ok(None);

    let (status, timed_out) = match (child_result, terminal_restore_result) {
        (Ok(result), Ok(_)) => result,
        (Err(error), Ok(_)) => return Err(error),
        (Ok(_), Err(error)) => return Err(error).context("restore interactive terminal"),
        (Err(error), Err(restore_error)) => {
            return Err(error.context(format!(
                "interactive terminal restoration also failed: {restore_error}"
            )))
        }
    };

    #[cfg(unix)]
    let exit_status = {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
    };

    #[cfg(not(unix))]
    let exit_status = status.code();

    Ok(CommandOutput {
        // Interactive output goes directly to the terminal and is not
        // captured, so the receipt leaves the output digest unspecified.
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_digest: None,
        streamed: true,
        exit_status,
        timed_out,
        stdout_truncated: false,
        stderr_truncated: false,
        observed_side_effects: Vec::new(),
        cost: None,
    })
}

#[cfg(unix)]
struct ForegroundTerminal {
    fd: libc::c_int,
    foreground_group: libc::pid_t,
    settings: libc::termios,
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "terminal foreground and termios control via libc"
)]
fn capture_foreground_terminal() -> Result<Option<ForegroundTerminal>> {
    let fd = libc::STDIN_FILENO;
    // SAFETY: isatty only inspects the descriptor number; an unopened fd returns 0.
    if unsafe { libc::isatty(fd) } != 1 {
        return Ok(None);
    }

    // SAFETY: fd is the process's stdin, just confirmed to be a terminal.
    let foreground_group = unsafe { libc::tcgetpgrp(fd) };
    if foreground_group < 0 {
        return Err(io::Error::last_os_error()).context("read terminal foreground process group");
    }
    // SAFETY: getpgrp takes no arguments and cannot fail.
    let caller_group = unsafe { libc::getpgrp() };
    if foreground_group != caller_group {
        return Err(anyhow!(
            "interactive command must be started from the terminal foreground"
        ));
    }

    let mut settings = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: settings.as_mut_ptr() is valid for writes of one termios for the call.
    if unsafe { libc::tcgetattr(fd, settings.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error()).context("read terminal settings");
    }

    Ok(Some(ForegroundTerminal {
        fd,
        foreground_group,
        // SAFETY: tcgetattr returned success above, so it fully initialized settings.
        settings: unsafe { settings.assume_init() },
    }))
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "terminal foreground and termios control via libc"
)]
fn set_foreground_terminal_group(
    terminal: &ForegroundTerminal,
    process_group: libc::pid_t,
) -> io::Result<()> {
    let _blocked_sigttou = BlockSigttou::new()?;
    // SAFETY: terminal.fd is the terminal stdin captured by capture_foreground_terminal.
    if unsafe { libc::tcsetpgrp(terminal.fd, process_group) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "terminal foreground and termios control via libc"
)]
fn restore_foreground_terminal(terminal: &ForegroundTerminal) -> io::Result<()> {
    let foreground_result = set_foreground_terminal_group(terminal, terminal.foreground_group);
    let _blocked_sigttou = BlockSigttou::new()?;
    let settings_result =
        // SAFETY: terminal.settings is an initialized termios read from the same fd.
        if unsafe { libc::tcsetattr(terminal.fd, libc::TCSANOW, &terminal.settings) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
    foreground_result.and(settings_result)
}

/// A process that hands the terminal away becomes a background process group.
/// POSIX sends SIGTTOU for `tcsetpgrp` in that state, so block it for the
/// calling thread while restoring foreground ownership.
#[cfg(unix)]
struct BlockSigttou(libc::sigset_t);

#[cfg(unix)]
#[expect(unsafe_code, reason = "per-thread signal mask via libc")]
impl BlockSigttou {
    fn new() -> io::Result<Self> {
        // SAFETY: sigset_t is a plain C bitset for which all-zero bytes are valid.
        let mut blocked = unsafe { std::mem::zeroed::<libc::sigset_t>() };
        // SAFETY: both calls receive a pointer to the local, exclusively borrowed set.
        if unsafe { libc::sigemptyset(&mut blocked) } < 0
            // SAFETY: as above.
            || unsafe { libc::sigaddset(&mut blocked, libc::SIGTTOU) } < 0
        {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: sigset_t is a plain C bitset for which all-zero bytes are valid.
        let mut previous = unsafe { std::mem::zeroed::<libc::sigset_t>() };
        // SAFETY: blocked is initialized and previous is a writable local; the mask
        // change is per-thread and Drop restores it on this same thread.
        let result = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous) };
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        Ok(Self(previous))
    }
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "per-thread signal mask via libc")]
impl Drop for BlockSigttou {
    fn drop(&mut self) {
        // SAFETY: self.0 is the mask pthread_sigmask returned in new(); a null old-set
        // pointer is permitted.
        unsafe {
            let _ = libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, std::ptr::null_mut());
        }
    }
}

#[cfg(unix)]
fn configure_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // Put cargo/the typed target in a fresh group so a timeout cannot leave a
    // descendant (provider, psql, or helper shell) running after the receipt
    // has declared the command timed out.
    command.process_group(0);
}

#[cfg(not(unix))]
fn configure_process_group(_command: &mut Command) {}

#[cfg(unix)]
#[expect(unsafe_code, reason = "process-group kill via libc")]
fn terminate_process_group(child: &mut Child) {
    let pid = child.id();
    if pid <= i32::MAX as u32 {
        // The negative pid addresses the process group created above.
        // SAFETY: kill has no memory-safety preconditions. The child is not yet reaped,
        // so its pid, and the group it leads, cannot have been reused.
        unsafe {
            let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

#[cfg(not(unix))]
fn terminate_process_group(child: &mut Child) {
    let _ = child.kill();
}

/// Maximum retained bytes per captured stream; excess is drained and hashed.
const CAPTURE_LIMIT: usize = 4 * 1024 * 1024;
struct CapturedPipe {
    bytes: Vec<u8>,
    digest: String,
    truncated: bool,
}

fn read_pipe_in_thread<R>(
    reader: Option<R>,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<Result<CapturedPipe>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut digest = Sha256::new();
        let mut truncated = false;
        if let Some(mut reader) = reader {
            let mut buffer = [0u8; 8192];
            while !stop.load(Ordering::Acquire) {
                let read = match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error.into()),
                };
                digest.update(&buffer[..read]);
                let retained = read.min(CAPTURE_LIMIT - bytes.len());
                bytes.extend_from_slice(&buffer[..retained]);
                truncated |= retained < read;
            }
        }
        Ok(CapturedPipe {
            bytes,
            digest: format!("sha256:{:x}", digest.finalize()),
            truncated,
        })
    })
}

fn stream_pipe_in_thread<R, W>(
    reader: Option<R>,
    writer: W,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<Result<String>>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    thread::spawn(move || stream_pipe_cancellable(reader, writer, &stop))
}

#[cfg(test)]
fn stream_pipe<R: Read, W: Write>(reader: Option<R>, writer: W) -> Result<String> {
    stream_pipe_cancellable(reader, writer, &AtomicBool::new(false))
}

fn stream_pipe_cancellable<R, W>(
    reader: Option<R>,
    mut writer: W,
    stop: &AtomicBool,
) -> Result<String>
where
    R: Read,
    W: Write,
{
    let Some(mut reader) = reader else {
        return Ok(digest_bytes(&[]));
    };
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 8192];
    while !stop.load(Ordering::Acquire) {
        let read = match reader.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        let mut remaining = &buffer[..read];
        while !remaining.is_empty() && !stop.load(Ordering::Acquire) {
            match writer.write(remaining) {
                Ok(0) => return Err(io::Error::from(ErrorKind::WriteZero).into()),
                Ok(written) => remaining = &remaining[written..],
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) if stop.load(Ordering::Acquire) => break,
                Err(error) => return Err(error.into()),
            }
        }
        if !remaining.is_empty() {
            break;
        }
        writer.flush()?;
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace with one path crate, its built binary and dep-info, and a
    /// stand-in `cargo` that reports that binary and counts its runs.
    #[cfg(unix)]
    struct FastPathWorkspace {
        root: PathBuf,
        binary: PathBuf,
        source: PathBuf,
        calls: PathBuf,
        executor: ProcessExecutor,
    }

    #[cfg(unix)]
    impl FastPathWorkspace {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            let root =
                std::env::temp_dir().join(format!("hsm-runner-fast-path-{}", Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let source = root.join("crates/tool/src/main.rs");
            fs::create_dir_all(source.parent().unwrap()).unwrap();
            fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
            fs::write(root.join("Cargo.lock"), "").unwrap();
            fs::write(root.join("crates/tool/Cargo.toml"), "[package]\n").unwrap();
            fs::write(&source, "fn main() {}\n").unwrap();
            let binary = root.join("target/debug/tool");
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            fs::write(&binary, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(
                root.join("target/debug/tool.d"),
                format!("{}: {}\n", binary.display(), source.display()),
            )
            .unwrap();
            let calls = root.join("cargo-calls");
            let cargo = root.join("fake-cargo");
            let artifact = json!({
                "reason": "compiler-artifact",
                "manifest_path": root.join("crates/tool/Cargo.toml"),
                "executable": binary,
                "target": {"kind": ["bin"]},
            });
            fs::write(
                &cargo,
                format!(
                    "#!/bin/sh\necho run >> '{}'\necho '{artifact}'\n",
                    calls.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
            let workspace = Self {
                executor: ProcessExecutor {
                    repository_root: root.clone(),
                    cargo_program: cargo.display().to_string(),
                    target_dir: root.join("target"),
                },
                root,
                binary,
                source,
                calls,
            };
            // Inputs predate the binary, as after a real build.
            workspace.age(&workspace.binary, 0);
            for input in ["Cargo.toml", "Cargo.lock", "crates/tool/Cargo.toml"] {
                workspace.age(&workspace.root.join(input), 60);
            }
            workspace.age(&workspace.source, 60);
            workspace
        }

        fn age(&self, path: &Path, seconds: u64) {
            let when = std::time::SystemTime::now() - Duration::from_secs(seconds + 60);
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }

        fn prepare(&self) -> PathBuf {
            let target = CommandTarget {
                typed_target: PathBuf::from("crates/tool/src/main.rs"),
                argv: Vec::new(),
                stdio: StdioMode::Captured,
            };
            self.executor
                .prepare(&target, Duration::from_secs(10))
                .expect("prepare")
                .program
        }

        fn cargo_runs(&self) -> usize {
            fs::read_to_string(&self.calls)
                .map(|calls| calls.lines().count())
                .unwrap_or(0)
        }
    }

    #[cfg(unix)]
    impl Drop for FastPathWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_typed_target_starts_without_cargo() {
        let workspace = FastPathWorkspace::new();
        assert_eq!(workspace.prepare(), workspace.binary);
        assert_eq!(workspace.cargo_runs(), 1, "the first launch builds");
        assert_eq!(workspace.prepare(), workspace.binary);
        assert_eq!(
            workspace.cargo_runs(),
            1,
            "an unchanged target must not wait on cargo again"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_changed_input_sends_the_typed_target_back_to_cargo() {
        let workspace = FastPathWorkspace::new();
        workspace.prepare();
        fs::write(&workspace.source, "fn main() { println!(); }\n").unwrap();
        workspace.prepare();
        assert_eq!(workspace.cargo_runs(), 2, "an edited source rebuilds");

        workspace.age(&workspace.source, 60);
        fs::write(workspace.root.join("Cargo.lock"), "# bumped\n").unwrap();
        workspace.prepare();
        assert_eq!(workspace.cargo_runs(), 3, "a lockfile change rebuilds");

        workspace.age(&workspace.root.join("Cargo.lock"), 60);
        fs::remove_file(workspace.root.join("target/debug/tool.d")).unwrap();
        workspace.prepare();
        assert_eq!(workspace.cargo_runs(), 4, "missing dep-info rebuilds");
    }

    // Direct --include-ignored runs also need an owned host with undrained pipes.
    #[cfg(unix)]
    #[test]
    #[ignore = "fixture executed by streaming_deadline_survives_host_backpressure"]
    fn streaming_backpressure_child_fixture() {
        if std::env::var_os("HSM_TEST_STREAM_BACKPRESSURE_CHANNEL").is_none()
            && std::env::var_os("HSM_TEST_STREAM_BACKPRESSURE_MARKER").is_none()
        {
            return streaming_deadline_survives_host_backpressure();
        }
        let channel = std::env::var("HSM_TEST_STREAM_BACKPRESSURE_CHANNEL").unwrap();
        let marker = std::env::var_os("HSM_TEST_STREAM_BACKPRESSURE_MARKER").unwrap();
        fs::write(&marker, b"entered").unwrap();
        let script = if channel == "stderr" {
            "dd if=/dev/zero bs=8192 count=128 >&2 2>/dev/null"
        } else {
            "dd if=/dev/zero bs=8192 count=128 2>/dev/null"
        };
        let prepared = PreparedCommand {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), script.into()],
            stdio: StdioMode::Streaming,
        };
        let started = Instant::now();
        let output = ProcessExecutor::new(std::env::temp_dir())
            .execute(&prepared, Duration::from_millis(150))
            .unwrap();
        assert!(
            output.timed_out,
            "saturated host {channel} must exhaust the command deadline"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "host {channel} backpressure escaped the deadline"
        );
        fs::write(&marker, b"completed").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn streaming_deadline_survives_host_backpressure() {
        for channel in ["stdout", "stderr"] {
            let marker =
                std::env::temp_dir().join(format!("hsm-stream-backpressure-{}", Uuid::new_v4()));
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "tests::streaming_backpressure_child_fixture",
                    "--ignored",
                    "--nocapture",
                ])
                .env("HSM_TEST_STREAM_BACKPRESSURE_CHANNEL", channel)
                .env("HSM_TEST_STREAM_BACKPRESSURE_MARKER", &marker)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut host = command.spawn().unwrap();
            // Always drain and join before asserting, even when the old writer
            // strands the subprocess. This releases its blocked Write and
            // permits its normal child/process-group cleanup to complete.
            thread::sleep(Duration::from_secs(2));
            // The libtest summary may itself block after the API completes;
            // observe the fixture's completion seam rather than process exit.
            let completed_before_drain =
                fs::read_to_string(&marker).unwrap_or_default() == "completed";
            let stdout = host.stdout.take().unwrap();
            let stderr = host.stderr.take().unwrap();
            let stdout_drain = thread::spawn(move || io::copy(&mut { stdout }, &mut io::sink()));
            let stderr_drain = thread::spawn(move || io::copy(&mut { stderr }, &mut io::sink()));
            let status = host.wait().unwrap();
            stdout_drain.join().unwrap().unwrap();
            stderr_drain.join().unwrap().unwrap();
            let completed = fs::read_to_string(&marker).unwrap_or_default() == "completed";
            let _ = fs::remove_file(&marker);
            assert!(
                completed,
                "streaming {channel} child fixture must actually run and finish its assertions"
            );
            assert!(
                completed_before_drain,
                "command deadline waited for host {channel} to drain"
            );
            assert!(
                status.success(),
                "public streaming {channel} fixture failed: {status}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn captured_descendant_pipes_remain_subject_to_deadline() {
        let started = Instant::now();
        let prepared = PreparedCommand {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), "sleep 2 & exit 0".into()],
            stdio: StdioMode::Captured,
        };
        let output = ProcessExecutor::new(std::env::temp_dir())
            .execute(&prepared, Duration::from_millis(100))
            .unwrap();
        assert!(output.timed_out, "inherited pipes must obey the deadline");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn streaming_descendant_pipes_remain_subject_to_deadline() {
        let started = Instant::now();
        let prepared = PreparedCommand {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), "sleep 2 & exit 0".into()],
            stdio: StdioMode::Streaming,
        };
        let output = ProcessExecutor::new(std::env::temp_dir())
            .execute(&prepared, Duration::from_millis(100))
            .unwrap();
        assert!(
            output.timed_out,
            "inherited streaming pipes must obey the deadline"
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn captured_output_is_bounded_but_digest_covers_entire_stream() {
        let expected_digest = digest_bytes(&vec![0u8; 513 * 8192]);
        let prepared = PreparedCommand {
            program: "/bin/sh".into(),
            argv: vec!["-c".into(), "dd if=/dev/zero bs=8192 count=513 2>/dev/null; dd if=/dev/zero bs=8192 count=513 >&2 2>/dev/null".into()],
            stdio: StdioMode::Captured,
        };
        let output = ProcessExecutor::new(std::env::temp_dir())
            .execute(&prepared, Duration::from_secs(5))
            .unwrap();
        assert!(!output.timed_out);
        assert_eq!(output.stdout.len(), CAPTURE_LIMIT);
        assert_eq!(output.stderr.len(), CAPTURE_LIMIT);
        assert!(output.stdout_truncated);
        assert!(output.stderr_truncated);
        assert_eq!(
            output.stdout_digest.as_deref(),
            Some(expected_digest.as_str())
        );
    }

    #[cfg(unix)]
    #[test]
    fn streaming_pipe_forwards_before_the_child_closes_stdout() {
        use std::os::unix::net::UnixStream;

        #[derive(Clone)]
        struct SharedWriter(Arc<Mutex<Vec<u8>>>);

        impl Write for SharedWriter {
            fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buffer);
                Ok(buffer.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let (mut producer, consumer) = UnixStream::pair().expect("pipe");
        let forwarded = Arc::new(Mutex::new(Vec::new()));
        let sink = SharedWriter(forwarded.clone());
        let pump = thread::spawn(move || stream_pipe(Some(consumer), sink));

        producer.write_all(b"initialize-response\n").expect("write");
        let deadline = Instant::now() + Duration::from_secs(1);
        while forwarded.lock().unwrap().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            *forwarded.lock().unwrap(),
            b"initialize-response\n",
            "ACP initialization must reach the parent before the child exits"
        );

        producer.write_all(b"turn-response\n").expect("write");
        drop(producer);
        let digest = pump.join().expect("pump thread").expect("stream pipe");
        assert_eq!(
            digest,
            digest_bytes(b"initialize-response\nturn-response\n")
        );
    }

    #[test]
    fn runner_executes_a_typed_command_and_persists_a_complete_receipt() {
        let operation = test_operation(
            "company_os.test.echo",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        let executor = ScriptedExecutor::success(b"typed output", b"");
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                vec!["hello".into()],
                CommandContext::test_default(),
            )
            .expect("typed command should run");

        assert_eq!(result.output.stdout, b"typed output");
        assert_eq!(result.receipt.schema, COMMAND_RECEIPT_SCHEMA);
        assert_eq!(result.receipt.command_id, "company_os.test.echo");
        assert_eq!(result.receipt.command_version, "1.2.3");
        assert_eq!(result.receipt.status, CommandStatus::Succeeded);
        assert_eq!(result.receipt.attempts, 1);
        assert!(result.receipt.duration_ms < 10_000);
        assert!(result.receipt.input_digest.starts_with("sha256:"));
        assert!(result.receipt.result_digest.is_some());
        assert_eq!(result.receipt.approval_id, None);
        assert_eq!(result.receipt.declared_side_effects, vec![SideEffect::None]);
        assert_eq!(executor.calls(), 1);
        assert_eq!(ledger.receipts().len(), 1);
    }

    #[test]
    fn delegated_policy_is_refused_before_the_typed_target_runs() {
        let mut operation = test_operation(
            "company_os.test.delegated",
            RetryStrategy::None,
            IdempotencyMode::Delegated,
        );
        operation.timeout = TimeoutPolicy::Delegated;
        let executor = ScriptedExecutor::success(b"must not run", b"");
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("policy refusals still produce receipts");

        assert_eq!(result.receipt.status, CommandStatus::Refused);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("timeout")));
        assert_eq!(executor.calls(), 0);
        assert_eq!(ledger.receipts().len(), 1);
    }

    #[test]
    fn bounded_retry_retries_only_a_transient_exit_and_records_attempts() {
        let mut operation = test_operation(
            "company_os.test.retry",
            RetryStrategy::BoundedFixed,
            IdempotencyMode::Inherent,
        );
        operation.retry_policy.max_attempts = 2;
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(75, b"temporary", b""),
            CommandOutput::exit(0, b"recovered", b""),
        ]);
        let runner = CommandRunner::new(executor.clone(), MemoryLedger::default());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("transient failure should be retried");

        assert_eq!(result.receipt.status, CommandStatus::Succeeded);
        assert_eq!(result.receipt.attempts, 2);
        assert_eq!(result.output.stdout, b"recovered");
        assert_eq!(executor.calls(), 2);
    }

    #[test]
    fn retry_evidence_is_unioned_and_same_unit_cost_is_summed() {
        let mut operation = test_operation(
            "company_os.test.retry_evidence",
            RetryStrategy::BoundedFixed,
            IdempotencyMode::Inherent,
        );
        operation.retry_policy.max_attempts = 2;
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(TRANSIENT_EXIT_STATUS, b"temporary", b"").with_evidence(
                vec![SideEffect::Database],
                Some(CommandCost {
                    amount_microunits: 7,
                    unit: "request".into(),
                }),
            ),
            CommandOutput::exit(0, b"recovered", b"").with_evidence(
                vec![SideEffect::Process, SideEffect::Database],
                Some(CommandCost {
                    amount_microunits: 11,
                    unit: "request".into(),
                }),
            ),
        ]);

        let result = CommandRunner::new(executor, MemoryLedger::default())
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("retry with executor evidence");

        assert_eq!(result.receipt.status, CommandStatus::Succeeded);
        assert_eq!(result.receipt.attempts, 2);
        assert_eq!(
            result.receipt.observed_side_effects,
            vec![SideEffect::Database, SideEffect::Process]
        );
        assert_eq!(
            result.receipt.cost,
            Some(CommandCost {
                amount_microunits: 18,
                unit: "request".into(),
            })
        );
    }

    #[test]
    fn non_idempotent_commands_cannot_enable_retries() {
        let operation = test_operation(
            "company_os.test.unsafe_retry",
            RetryStrategy::BoundedFixed,
            IdempotencyMode::NonIdempotent,
        );
        let executor = ScriptedExecutor::success(b"must not run", b"");
        let runner = CommandRunner::new(executor.clone(), MemoryLedger::default());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("unsafe retry refusal should be receipted");

        assert_eq!(result.receipt.status, CommandStatus::Refused);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("idempotent")));
        assert_eq!(executor.calls(), 0);
    }

    #[test]
    fn none_retry_strategy_cannot_retry_a_transient_exit() {
        let mut operation = test_operation(
            "company_os.test.invalid_none_retry",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        operation.retry_policy.max_attempts = 2;
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(TRANSIENT_EXIT_STATUS, b"temporary", b""),
            CommandOutput::exit(0, b"must not run", b""),
        ]);
        let runner = CommandRunner::new(executor.clone(), MemoryLedger::default());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("invalid retry policy should be receipted");

        assert_eq!(result.receipt.status, CommandStatus::Refused);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("max_attempts=1")));
        assert_eq!(executor.calls(), 0);
    }

    #[test]
    fn executor_failure_with_declared_effects_requires_reconciliation() {
        let mut operation = test_operation(
            "company_os.test.ambiguous_effect",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        operation.side_effects = vec![SideEffect::ExternalSystem];
        operation.authority = Authority::ExternalSideEffect;
        let runner = CommandRunner::new(FailingExecutor, MemoryLedger::default());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("ambiguous executor failure should be receipted");

        assert_eq!(result.receipt.status, CommandStatus::ReconciliationRequired);
        assert_eq!(result.receipt.attempts, 1);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("ambiguous")));
    }

    #[test]
    fn prepare_failure_is_an_unambiguous_failure_with_no_attempts() {
        let mut operation = test_operation(
            "company_os.test.unbuildable",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        operation.side_effects = vec![SideEffect::ExternalSystem];
        let runner = CommandRunner::new(UnpreparableExecutor, MemoryLedger::default());

        let result = runner
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("prepare failure should be receipted");

        assert_eq!(result.receipt.status, CommandStatus::Failed);
        assert_eq!(result.receipt.attempts, 0);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("could not be prepared")));
    }

    #[test]
    fn preparation_timeout_is_receipted_as_a_timeout() {
        struct TimedOutPreparationExecutor;

        impl CommandExecutor for TimedOutPreparationExecutor {
            fn prepare(
                &self,
                _target: &CommandTarget,
                timeout: Duration,
            ) -> Result<PreparedCommand> {
                Err(anyhow!(CommandPreparationTimedOut {
                    manifest: PathBuf::from("crates/test/Cargo.toml"),
                    timeout,
                }))
            }

            fn execute(
                &self,
                _prepared: &PreparedCommand,
                _timeout: Duration,
            ) -> Result<CommandOutput> {
                unreachable!("execute must not run after preparation times out")
            }
        }

        let operation = test_operation(
            "company_os.test.prepare_timeout",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        let result = CommandRunner::new(TimedOutPreparationExecutor, MemoryLedger::default())
            .run_resolved(
                resolved_operation(operation),
                Vec::new(),
                CommandContext::test_default(),
            )
            .expect("preparation timeout should be receipted");

        assert_eq!(result.receipt.status, CommandStatus::TimedOut);
        assert_eq!(result.receipt.attempts, 0);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("preparation exceeded")));
    }

    #[test]
    fn keyed_idempotency_replays_without_invoking_the_target_again() {
        let operation = test_operation(
            "company_os.test.keyed",
            RetryStrategy::None,
            IdempotencyMode::Keyed,
        );
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(0, b"first", b""),
            CommandOutput::exit(0, b"must not run", b""),
        ]);
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());
        let mut context = CommandContext::test_default();
        context.idempotency_key = Some("deploy-2026-09-04".into());

        let first = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                vec!["same".into()],
                context.clone(),
            )
            .expect("first keyed run");
        let second = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                vec!["same".into()],
                context.clone(),
            )
            .expect("second keyed run");
        let rebound = runner
            .run_resolved(
                resolved_operation(operation),
                vec!["different".into()],
                context,
            )
            .expect("rebound keyed run");

        assert_eq!(first.receipt.status, CommandStatus::Succeeded);
        assert_eq!(second.receipt.status, CommandStatus::Replayed);
        assert_eq!(second.receipt.result_digest, first.receipt.result_digest);
        assert_eq!(rebound.receipt.status, CommandStatus::Refused);
        assert!(rebound
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("different inputs")));
        assert_eq!(executor.calls(), 1);
        assert_eq!(ledger.receipts().len(), 3);
    }

    #[test]
    fn approved_keyed_retry_replays_after_the_one_shot_approval_is_consumed() {
        let mut operation = test_operation(
            "company_os.test.approved_keyed",
            RetryStrategy::None,
            IdempotencyMode::Keyed,
        );
        operation.approval_class = ApprovalClass::Required;
        operation.authority = Authority::ExternalSideEffect;
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(0, b"first", b""),
            CommandOutput::exit(0, b"must not run", b""),
        ]);
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());
        let mut context = CommandContext::test_default();
        context.idempotency_key = Some("approved-key".into());
        let approval_id = Uuid::new_v4();
        context.approval_reference = Some(approval_id);

        let input_digest = digest_json(&json!({
            "operation": operation.id,
            "version": operation.version,
            "argv": Vec::<String>::new(),
        }))
        .expect("digest");
        ledger.approve(approval_id, &input_digest, "reviewer");
        context.actor = Some("operator".into());

        let first = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                Vec::new(),
                context.clone(),
            )
            .expect("approved keyed run");
        let second = runner
            .run_resolved(resolved_operation(operation), Vec::new(), context)
            .expect("approved keyed replay");

        assert_eq!(first.receipt.status, CommandStatus::Succeeded);
        assert_eq!(first.receipt.approval_id, Some(approval_id));
        assert_eq!(second.receipt.status, CommandStatus::Replayed);
        assert_eq!(second.receipt.result_digest, first.receipt.result_digest);
        assert_eq!(executor.calls(), 1);
    }

    #[test]
    fn keyed_claim_without_a_durable_receipt_requires_reconciliation() {
        let operation = test_operation(
            "company_os.test.keyed_crash",
            RetryStrategy::None,
            IdempotencyMode::Keyed,
        );
        let ledger = MemoryLedger::default();
        let mut context = CommandContext::test_default();
        context.idempotency_key = Some("crashed".into());

        // A prior process claimed the key and died before recording.
        let crashed = Uuid::new_v4();
        let input_digest = digest_json(&json!({
            "operation": operation.id,
            "version": operation.version,
            "argv": Vec::<String>::new(),
        }))
        .expect("digest");
        let admitted = ledger
            .admit(&AdmissionRequest {
                execution_id: crashed,
                command_id: operation.id.clone(),
                command_version: operation.version.clone(),
                input_digest,
                company_id: None,
                actor: None,
                idempotency_key_digest: Some(digest_text("crashed")),
                approval_reference: None,
            })
            .expect("claim");
        assert_eq!(admitted, Admission::Execute { approval: None });

        let executor = ScriptedExecutor::success(b"must not run", b"");
        let runner = CommandRunner::new(executor.clone(), ledger.clone());
        let result = runner
            .run_resolved(resolved_operation(operation), Vec::new(), context)
            .expect("held claim is receipted");

        assert_eq!(result.receipt.status, CommandStatus::ReconciliationRequired);
        assert!(result
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains(&crashed.to_string())));
        assert_eq!(executor.calls(), 0);
    }

    #[test]
    fn approval_required_is_refused_without_a_reference_and_verified_by_the_ledger() {
        let mut operation = test_operation(
            "company_os.test.deploy",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        operation.approval_class = ApprovalClass::Required;
        operation.authority = Authority::ExternalSideEffect;
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(0, b"deployed", b""),
            CommandOutput::exit(0, b"must not run", b""),
        ]);
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());

        let missing = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                vec!["prod".into()],
                CommandContext::test_default(),
            )
            .expect("missing approval is receipted");
        assert_eq!(missing.receipt.status, CommandStatus::Refused);
        assert!(missing
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("approval")));

        let unknown_id = Uuid::new_v4();
        let mut context = CommandContext::test_default();
        context.approval_reference = Some(unknown_id);
        context.actor = Some("deployer".into());
        let unknown = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                vec!["prod".into()],
                context.clone(),
            )
            .expect("unknown approval is receipted");
        assert_eq!(unknown.receipt.status, CommandStatus::Refused);
        assert_eq!(executor.calls(), 0);

        let approval_id = Uuid::new_v4();
        let input_digest = digest_json(&json!({
            "operation": operation.id,
            "version": operation.version,
            "argv": ["prod"],
        }))
        .expect("digest");
        ledger.approve(approval_id, &input_digest, "reviewer");
        context.approval_reference = Some(approval_id);

        let admitted = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                vec!["prod".into()],
                context.clone(),
            )
            .expect("approved run");
        assert_eq!(admitted.receipt.status, CommandStatus::Succeeded);
        assert_eq!(admitted.receipt.approval_id, Some(approval_id));
        assert_eq!(executor.calls(), 1);

        let consumed = runner
            .run_resolved(resolved_operation(operation), vec!["prod".into()], context)
            .expect("consumed approval is receipted");
        assert_eq!(consumed.receipt.status, CommandStatus::Refused);
        assert_eq!(executor.calls(), 1);
    }

    #[test]
    fn an_approval_without_an_acting_principal_is_refused() {
        let mut operation = test_operation(
            "company_os.test.deploy",
            RetryStrategy::None,
            IdempotencyMode::Inherent,
        );
        operation.approval_class = ApprovalClass::Required;
        operation.authority = Authority::ExternalSideEffect;
        let executor = ScriptedExecutor::sequence([CommandOutput::exit(0, b"must not run", b"")]);
        let ledger = MemoryLedger::default();
        let runner = CommandRunner::new(executor.clone(), ledger.clone());
        let approval_id = Uuid::new_v4();
        let input_digest = digest_json(&json!({
            "operation": operation.id,
            "version": operation.version,
            "argv": ["prod"],
        }))
        .expect("digest");
        ledger.approve(approval_id, &input_digest, "reviewer");
        let mut context = CommandContext::test_default();
        context.approval_reference = Some(approval_id);

        let anonymous = runner
            .run_resolved(resolved_operation(operation), vec!["prod".into()], context)
            .expect("an actor-less approval is receipted");
        assert_eq!(anonymous.receipt.status, CommandStatus::Refused);
        assert!(anonymous
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("acting principal")));
        assert_eq!(executor.calls(), 0);
    }

    #[test]
    fn file_ledger_claims_atomically_and_refuses_approvals() {
        let root = std::env::temp_dir().join(format!("hsm-command-ledger-{}", Uuid::new_v4()));
        let ledger = FileLedger::new(&root).expect("ledger");
        let operation = test_operation(
            "company_os.test.file_keyed",
            RetryStrategy::None,
            IdempotencyMode::Keyed,
        );
        let executor = ScriptedExecutor::sequence([
            CommandOutput::exit(0, b"first", b""),
            CommandOutput::exit(0, b"must not run", b""),
        ]);
        let runner = CommandRunner::new(executor.clone(), ledger);
        let mut context = CommandContext::test_default();
        context.idempotency_key = Some("file-key".into());

        let first = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                Vec::new(),
                context.clone(),
            )
            .expect("first");
        let second = runner
            .run_resolved(
                resolved_operation(operation.clone()),
                Vec::new(),
                context.clone(),
            )
            .expect("second");
        assert_eq!(first.receipt.status, CommandStatus::Succeeded);
        assert_eq!(second.receipt.status, CommandStatus::Replayed);
        assert_eq!(executor.calls(), 1);

        let mut gated = operation;
        gated.approval_class = ApprovalClass::Required;
        gated.idempotency.mode = IdempotencyMode::Inherent;
        context.approval_reference = Some(Uuid::new_v4());
        let refused = runner
            .run_resolved(resolved_operation(gated), Vec::new(), context)
            .expect("refused");
        assert_eq!(refused.receipt.status, CommandStatus::Refused);
        assert!(refused
            .receipt
            .error
            .as_deref()
            .is_some_and(|error| error.contains("no approvals authority")));
        assert_eq!(executor.calls(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dispatcher_resolves_checked_in_pack_operations_by_id_and_legacy_path() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root");
        let dispatcher = Dispatcher::load(&root).expect("checked-in registry validates");

        let (by_id, args) = dispatcher
            .resolve(
                &OperationSelector::Operation("company_os.pack.validate".into()),
                &["packs/example".into()],
            )
            .expect("resolve by id");
        assert_eq!(by_id.operation.id, "company_os.pack.validate");
        assert_eq!(by_id.legacy_path, "scripts/company-os-pack");
        assert_eq!(args, vec!["packs/example".to_string()]);

        let (by_path, args) = dispatcher
            .resolve(
                &OperationSelector::LegacyPath("scripts/company-os-pack".into()),
                &["validate".into(), "packs/example".into()],
            )
            .expect("resolve by legacy path");
        assert_eq!(by_path.operation.id, by_id.operation.id);
        assert_eq!(
            args,
            vec!["packs/example".to_string()],
            "the argv prefix is not duplicated"
        );

        assert!(dispatcher
            .resolve(
                &OperationSelector::Operation("company_os.pack.nonexistent".into()),
                &[],
            )
            .is_err());

        let (provider_launch, _) = dispatcher
            .resolve(
                &OperationSelector::Operation("company_os.provider.launch".into()),
                &[],
            )
            .expect("resolve streaming provider launch");
        assert_eq!(provider_launch.operation.stdio, StdioMode::Streaming);
    }

    #[test]
    fn runtime_dispatch_ignores_only_additive_inventory_coverage_drift() {
        let additive_drift = vec![
            "inventory expected 167 files but discovered 168".to_owned(),
            "unregistered inventory file: scripts/company_os_new_probe.py".to_owned(),
        ];
        assert!(runtime_blocking_registry_errors(&additive_drift).is_empty());

        let malformed_policy = vec![
            "unregistered inventory file: scripts/company_os_new_probe.py".to_owned(),
            "commands[0]: duplicate id".to_owned(),
        ];
        assert_eq!(
            runtime_blocking_registry_errors(&malformed_policy),
            vec!["commands[0]: duplicate id"]
        );
    }

    #[test]
    fn cargo_messages_yield_exactly_one_binary_for_the_manifest() {
        let manifest = Path::new("/repo/crates/tool/Cargo.toml");
        let messages = concat!(
            "{\"reason\":\"compiler-artifact\",\"manifest_path\":\"/repo/crates/dep/Cargo.toml\",\"target\":{\"kind\":[\"lib\"]},\"executable\":null}\n",
            "{\"reason\":\"compiler-artifact\",\"manifest_path\":\"/repo/crates/tool/Cargo.toml\",\"target\":{\"kind\":[\"lib\"]},\"executable\":null}\n",
            "not json\n",
            "{\"reason\":\"compiler-artifact\",\"manifest_path\":\"/repo/crates/tool/Cargo.toml\",\"target\":{\"kind\":[\"bin\"]},\"executable\":\"/repo/target/debug/tool\"}\n",
            "{\"reason\":\"build-finished\",\"success\":true}\n",
        );
        let executable =
            executable_from_cargo_messages(messages.as_bytes(), manifest).expect("executable");
        assert_eq!(executable, PathBuf::from("/repo/target/debug/tool"));

        let none = executable_from_cargo_messages(b"{\"reason\":\"build-finished\"}\n", manifest);
        assert!(none.is_err());
    }

    fn test_operation(
        id: &str,
        retry_strategy: RetryStrategy,
        idempotency_mode: IdempotencyMode,
    ) -> ExecutionOperation {
        ExecutionOperation {
            id: id.into(),
            version: "1.2.3".into(),
            argv: vec!["test".into()],
            inputs: vec!["arguments".into()],
            outputs: vec!["stdout".into()],
            side_effects: vec![SideEffect::None],
            authority: Authority::ReadOnly,
            approval_class: ApprovalClass::None,
            timeout: TimeoutPolicy::Fixed { seconds: 1 },
            retry_policy: RetryPolicy {
                strategy: retry_strategy,
                max_attempts: 1,
            },
            idempotency: IdempotencyPolicy {
                mode: idempotency_mode,
                key_source: Some("test".into()),
            },
            receipt_schema: COMMAND_RECEIPT_SCHEMA.into(),
            stdio: StdioMode::Captured,
        }
    }

    fn resolved_operation(operation: ExecutionOperation) -> ResolvedCommand {
        ResolvedCommand {
            legacy_path: "scripts/test-command".into(),
            typed_target: "crates/test/src/main.rs".into(),
            operation,
        }
    }

    fn prepared(target: &CommandTarget) -> PreparedCommand {
        PreparedCommand {
            program: target.typed_target.clone(),
            argv: target.argv.clone(),
            stdio: target.stdio,
        }
    }

    #[derive(Clone)]
    struct ScriptedExecutor {
        outputs: Arc<Mutex<VecDeque<CommandOutput>>>,
        call_count: Arc<Mutex<usize>>,
    }

    impl ScriptedExecutor {
        fn success(stdout: &[u8], stderr: &[u8]) -> Self {
            Self::sequence([CommandOutput::exit(0, stdout, stderr)])
        }

        fn sequence(outputs: impl IntoIterator<Item = CommandOutput>) -> Self {
            Self {
                outputs: Arc::new(Mutex::new(outputs.into_iter().collect())),
                call_count: Arc::new(Mutex::new(0)),
            }
        }

        fn calls(&self) -> usize {
            *self
                .call_count
                .lock()
                .expect("call counter is not poisoned")
        }
    }

    impl CommandExecutor for ScriptedExecutor {
        fn prepare(&self, target: &CommandTarget, _timeout: Duration) -> Result<PreparedCommand> {
            Ok(prepared(target))
        }

        fn execute(
            &self,
            _prepared: &PreparedCommand,
            _timeout: Duration,
        ) -> Result<CommandOutput> {
            *self
                .call_count
                .lock()
                .expect("call counter is not poisoned") += 1;
            Ok(self
                .outputs
                .lock()
                .expect("scripted output queue is not poisoned")
                .pop_front()
                .unwrap_or_else(|| CommandOutput::exit(0, b"", b"")))
        }
    }

    struct FailingExecutor;

    impl CommandExecutor for FailingExecutor {
        fn prepare(&self, target: &CommandTarget, _timeout: Duration) -> Result<PreparedCommand> {
            Ok(prepared(target))
        }

        fn execute(
            &self,
            _prepared: &PreparedCommand,
            _timeout: Duration,
        ) -> Result<CommandOutput> {
            bail!("executor channel closed after dispatch")
        }
    }

    struct UnpreparableExecutor;

    impl CommandExecutor for UnpreparableExecutor {
        fn prepare(&self, _target: &CommandTarget, _timeout: Duration) -> Result<PreparedCommand> {
            bail!("cargo build failed: missing dependency")
        }

        fn execute(
            &self,
            _prepared: &PreparedCommand,
            _timeout: Duration,
        ) -> Result<CommandOutput> {
            unreachable!("execute must not run after prepare fails")
        }
    }
}
