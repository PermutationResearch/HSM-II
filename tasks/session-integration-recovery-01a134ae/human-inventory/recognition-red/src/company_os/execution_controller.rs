//! Single-writer execution controller — routes task runs to registered backends.
//!
//! Supported backends: HSM native worker (default) and RLM REPL. The former
//! remote-daemon poll/checkout lane is advertised as retired because it spawned
//! host processes outside ToolRegistry and the canonical worker receipt path.
//! The historical Claude/Ax HTTP
//! harness protocol remains below for standalone compatibility tests and
//! reconciliation of already-running records, but cannot admit new Company
//! task execution because it owns a separate inferred terminal grammar.

// Gate 4 deliberately leaves the legacy parser/settlement implementation
// compiled for compatibility tests and stale-run recovery while removing every
// production admission edge. Gate 6 owns physical module retirement.
#![allow(dead_code)]

use axum::{
    body::Bytes,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json, Router,
};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::task::{AbortHandle, JoinError, JoinHandle, JoinSet};
use url::Url;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::adapter_protocol::{canonical_execution_backend, HSM_NATIVE_WORKER_ID};
use super::execution_log;
use super::no_db;

const HARNESS_LEASE_DURATION_MS: i64 = 30_000;
const HARNESS_OWNER_TICK_MS: u64 = 10_000;
const HARNESS_LEASE_RENEWAL_CONCURRENCY: usize = 8;
const HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE: &str = "harness_owner_lease_expired";
const DEFAULT_HARNESS_STREAM_MAX_FRAME_BYTES: usize = 1024 * 1024;
const DEFAULT_HARNESS_STREAM_MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_HARNESS_STREAM_IDLE_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS: u64 = 60 * 60 * 1000;
/// Hard ceiling for one decoded NDJSON frame: 16 MiB.
const MAX_HARNESS_STREAM_FRAME_BYTES: u64 = 16 * 1024 * 1024;
/// Hard ceiling for one complete harness response: 512 MiB.
const MAX_HARNESS_STREAM_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Hard ceiling for inactivity before aborting a harness stream: 10 minutes.
const MAX_HARNESS_STREAM_IDLE_TIMEOUT_MS: u64 = 10 * 60 * 1000;
/// Hard ceiling for the complete request and proof-persistence cycle: 24 hours.
const MAX_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
static HARNESS_PROCESS_OWNER_ID: OnceLock<Uuid> = OnceLock::new();
static HARNESS_RUN_OWNER_SLOT: OnceLock<HarnessRunOwnerSlot> = OnceLock::new();

const HARNESS_START_INSERT_SQL: &str = r#"INSERT INTO agent_runs (company_id, task_id, external_system, status, meta)
       SELECT $1, $2, $3, 'running',
              jsonb_build_object(
                  'harness_owner_id', $4::text,
                  'harness_lease_expires_at_epoch_ms',
                  (extract(epoch FROM clock_timestamp()) * 1000)::bigint + $5::bigint,
                  'task_lifecycle_authority', 'none',
                  'result_classification', 'observational_nonterminal',
                  'runtime_composition_schema', $6::text,
                  'runtime_composition_digest', $7::text
              )
       FROM tasks
       WHERE id = $2 AND company_id = $1
       RETURNING id, (meta->>'harness_lease_expires_at_epoch_ms')::bigint"#;

const HARNESS_OWNER_LOCK_SQL: &str = r#"SELECT id
       FROM agent_runs
       WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
         AND external_system=$4
         AND meta->>'harness_owner_id'=$5
       FOR UPDATE"#;

const HARNESS_POST_LOCK_LIVE_LEASE_SQL: &str = r#"SELECT id
       FROM agent_runs
       WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
         AND external_system=$4
         AND meta->>'harness_owner_id'=$5
         AND jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'
         AND (meta->>'harness_lease_expires_at_epoch_ms')::numeric
               > floor(extract(epoch FROM clock_timestamp()) * 1000)"#;

fn harness_process_owner_id() -> Uuid {
    *HARNESS_PROCESS_OWNER_ID.get_or_init(Uuid::new_v4)
}

#[derive(Clone, Copy, Debug)]
struct HarnessStreamLimits {
    max_frame_bytes: usize,
    max_total_bytes: usize,
    idle_timeout: Duration,
    absolute_timeout: Duration,
}

impl HarnessStreamLimits {
    fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    fn from_lookup<F>(mut lookup: F) -> anyhow::Result<Self>
    where
        F: FnMut(&str) -> Option<String>,
    {
        fn positive_bounded_u64(
            raw: Option<String>,
            key: &str,
            default: u64,
            maximum: u64,
        ) -> anyhow::Result<u64> {
            let value = match raw {
                Some(raw) => raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| anyhow::anyhow!("{key} must be a positive integer"))?,
                None => default,
            };
            if value == 0 {
                anyhow::bail!("{key} must be greater than zero");
            }
            if value > maximum {
                anyhow::bail!("{key} must not exceed {maximum}");
            }
            Ok(value)
        }

        fn positive_usize(
            raw: Option<String>,
            key: &str,
            default: usize,
            maximum: u64,
        ) -> anyhow::Result<usize> {
            let value = positive_bounded_u64(raw, key, default as u64, maximum)?;
            usize::try_from(value).map_err(|_| anyhow::anyhow!("{key} is not supported here"))
        }

        fn positive_millis(
            raw: Option<String>,
            key: &str,
            default: u64,
            maximum: u64,
        ) -> anyhow::Result<Duration> {
            positive_bounded_u64(raw, key, default, maximum).map(Duration::from_millis)
        }

        let max_frame_bytes = positive_usize(
            lookup("HSM_HARNESS_STREAM_MAX_FRAME_BYTES"),
            "HSM_HARNESS_STREAM_MAX_FRAME_BYTES",
            DEFAULT_HARNESS_STREAM_MAX_FRAME_BYTES,
            MAX_HARNESS_STREAM_FRAME_BYTES,
        )?;
        let max_total_bytes = positive_usize(
            lookup("HSM_HARNESS_STREAM_MAX_TOTAL_BYTES"),
            "HSM_HARNESS_STREAM_MAX_TOTAL_BYTES",
            DEFAULT_HARNESS_STREAM_MAX_TOTAL_BYTES,
            MAX_HARNESS_STREAM_TOTAL_BYTES,
        )?;
        if max_total_bytes < max_frame_bytes {
            anyhow::bail!(
                "HSM_HARNESS_STREAM_MAX_TOTAL_BYTES must be at least HSM_HARNESS_STREAM_MAX_FRAME_BYTES"
            );
        }
        let idle_timeout = positive_millis(
            lookup("HSM_HARNESS_STREAM_IDLE_TIMEOUT_MS"),
            "HSM_HARNESS_STREAM_IDLE_TIMEOUT_MS",
            DEFAULT_HARNESS_STREAM_IDLE_TIMEOUT_MS,
            MAX_HARNESS_STREAM_IDLE_TIMEOUT_MS,
        )?;
        let absolute_timeout = positive_millis(
            lookup("HSM_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS"),
            "HSM_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS",
            DEFAULT_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS,
            MAX_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS,
        )?;
        Ok(Self {
            max_frame_bytes,
            max_total_bytes,
            idle_timeout,
            absolute_timeout,
        })
    }
}

struct HarnessNdjsonFramer {
    limits: HarnessStreamLimits,
    total_bytes: usize,
    partial_frame: Vec<u8>,
    frame_index: usize,
}

impl HarnessNdjsonFramer {
    fn new(limits: HarnessStreamLimits) -> Self {
        Self {
            limits,
            total_bytes: 0,
            partial_frame: Vec::new(),
            frame_index: 0,
        }
    }

    fn push_chunk(&mut self, chunk: &[u8]) -> anyhow::Result<Vec<Value>> {
        let total_bytes = self
            .total_bytes
            .checked_add(chunk.len())
            .ok_or_else(|| anyhow::anyhow!("harness response body byte count overflow"))?;
        if total_bytes > self.limits.max_total_bytes {
            anyhow::bail!(
                "harness response body exceeds configured {} byte limit",
                self.limits.max_total_bytes
            );
        }
        self.total_bytes = total_bytes;

        let mut events = Vec::new();
        let mut remaining = chunk;
        while let Some(newline) = remaining.iter().position(|byte| *byte == b'\n') {
            self.extend_partial(&remaining[..newline])?;
            self.frame_index += 1;
            if let Some(event) = self.parse_partial()? {
                events.push(event);
            }
            self.partial_frame.clear();
            remaining = &remaining[newline + 1..];
        }
        self.extend_partial(remaining)?;
        Ok(events)
    }

    fn finish(mut self) -> anyhow::Result<Vec<Value>> {
        if self.partial_frame.is_empty() {
            return Ok(Vec::new());
        }
        self.frame_index += 1;
        Ok(self.parse_partial()?.into_iter().collect())
    }

    fn extend_partial(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        let frame_bytes = self
            .partial_frame
            .len()
            .checked_add(bytes.len())
            .ok_or_else(|| anyhow::anyhow!("harness NDJSON frame byte count overflow"))?;
        if frame_bytes > self.limits.max_frame_bytes {
            anyhow::bail!(
                "harness NDJSON frame exceeds configured {} byte limit",
                self.limits.max_frame_bytes
            );
        }
        self.partial_frame.extend_from_slice(bytes);
        Ok(())
    }

    fn parse_partial(&self) -> anyhow::Result<Option<Value>> {
        if self.partial_frame.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice(&self.partial_frame)
            .map(Some)
            .map_err(|error| {
                anyhow::anyhow!("invalid harness NDJSON frame {}: {error}", self.frame_index)
            })
    }
}

struct HarnessStreamDeadlines {
    started_at: Instant,
    last_progress_at: Instant,
    idle_timeout: Duration,
    absolute_timeout: Duration,
}

impl HarnessStreamDeadlines {
    fn new(started_at: Instant, idle_timeout: Duration, absolute_timeout: Duration) -> Self {
        Self {
            started_at,
            last_progress_at: started_at,
            idle_timeout,
            absolute_timeout,
        }
    }

    fn note_progress(&mut self, now: Instant) {
        self.last_progress_at = now;
    }

    fn absolute_remaining(&self, now: Instant) -> anyhow::Result<Duration> {
        let absolute_elapsed = now.saturating_duration_since(self.started_at);
        if absolute_elapsed >= self.absolute_timeout {
            anyhow::bail!("harness response absolute timeout elapsed");
        }
        Ok(self.absolute_timeout - absolute_elapsed)
    }

    fn remaining(&self, now: Instant) -> anyhow::Result<Duration> {
        let absolute_remaining = self.absolute_remaining(now)?;
        let idle_elapsed = now.saturating_duration_since(self.last_progress_at);
        if idle_elapsed >= self.idle_timeout {
            anyhow::bail!("harness response idle timeout elapsed");
        }
        Ok(absolute_remaining.min(self.idle_timeout - idle_elapsed))
    }

    fn elapsed_error(&self, now: Instant) -> anyhow::Error {
        self.remaining(now)
            .expect_err("stream timeout elapsed before timeout future completed")
    }
}

async fn await_harness_absolute<T, F>(
    deadlines: &HarnessStreamDeadlines,
    phase: &'static str,
    future: F,
) -> anyhow::Result<T>
where
    F: Future<Output = T>,
{
    let remaining = deadlines.absolute_remaining(Instant::now())?;
    tokio::time::timeout(remaining, future)
        .await
        .map_err(|_| anyhow::anyhow!("harness response absolute timeout elapsed during {phase}"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HarnessFailureClass {
    Configuration,
    Transport,
    Timeout,
    Protocol,
    Persistence,
}

impl HarnessFailureClass {
    fn code(self) -> &'static str {
        match self {
            Self::Configuration => "harness_configuration_failure",
            Self::Transport => "harness_transport_failure",
            Self::Timeout => "harness_timeout",
            Self::Protocol => "harness_protocol_failure",
            Self::Persistence => "harness_persistence_failure",
        }
    }
}

#[derive(Debug)]
struct HarnessRunFailure {
    class: HarnessFailureClass,
    detail: anyhow::Error,
}

impl HarnessRunFailure {
    fn new(class: HarnessFailureClass, detail: impl Into<anyhow::Error>) -> Self {
        Self {
            class,
            detail: detail.into(),
        }
    }

    fn configuration(detail: impl Into<anyhow::Error>) -> Self {
        Self::new(HarnessFailureClass::Configuration, detail)
    }

    fn transport(detail: impl Into<anyhow::Error>) -> Self {
        Self::new(HarnessFailureClass::Transport, detail)
    }

    fn timeout(detail: impl Into<anyhow::Error>) -> Self {
        Self::new(HarnessFailureClass::Timeout, detail)
    }

    fn protocol(detail: impl Into<anyhow::Error>) -> Self {
        Self::new(HarnessFailureClass::Protocol, detail)
    }

    fn persistence(detail: impl Into<anyhow::Error>) -> Self {
        Self::new(HarnessFailureClass::Persistence, detail)
    }

    fn from_reqwest(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::timeout(error)
        } else if error.is_status() {
            Self::protocol(error)
        } else {
            Self::transport(error)
        }
    }

    fn public_message(&self) -> &'static str {
        self.class.code()
    }
}

impl std::fmt::Display for HarnessRunFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.detail.fmt(formatter)
    }
}

impl std::error::Error for HarnessRunFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.detail.as_ref())
    }
}

struct HarnessTerminalAdmission {
    backend: String,
    expected_terminal: &'static str,
    terminal_seen: bool,
}

impl HarnessTerminalAdmission {
    fn new(backend: &str) -> anyhow::Result<Self> {
        let expected_terminal = match backend {
            "claude_harness" => "background_completion",
            "ax_harness" => "ax_turn_complete",
            other => anyhow::bail!("unsupported harness backend for terminal admission: {other}"),
        };
        Ok(Self {
            backend: backend.to_string(),
            expected_terminal,
            terminal_seen: false,
        })
    }

    fn observe(&mut self, event: &Value) -> anyhow::Result<()> {
        if self.terminal_seen {
            anyhow::bail!("nonblank harness frame after terminal event");
        }
        let event_type = event
            .get("event_type")
            .and_then(Value::as_str)
            .unwrap_or("harness_event");
        if company_os_api::worker_events::is_host_only_execution_event(event_type) {
            anyhow::bail!(
                "host_only_execution_event: harness cannot attest worker prompt delivery"
            );
        }
        let is_terminal = matches!(event_type, "background_completion" | "ax_turn_complete");
        if !is_terminal {
            return Ok(());
        }
        if event_type != self.expected_terminal {
            anyhow::bail!(
                "unexpected terminal event {event_type} for backend {} (expected {})",
                self.backend,
                self.expected_terminal
            );
        }
        let success = event.get("success").and_then(Value::as_bool) == Some(true);
        let completed = event.get("harness_state").and_then(Value::as_str) == Some("completed");
        if !success || !completed {
            anyhow::bail!(
                "harness terminal {} reported failure or invalid state: success={:?} harness_state={:?}",
                self.expected_terminal,
                event.get("success"),
                event.get("harness_state")
            );
        }
        self.terminal_seen = true;
        Ok(())
    }

    fn finish(self) -> anyhow::Result<()> {
        if !self.terminal_seen {
            anyhow::bail!(
                "harness response missing successful terminal {} for backend {}",
                self.expected_terminal,
                self.backend
            );
        }
        Ok(())
    }
}

type HarnessRunFuture = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'static>>;

#[derive(Clone)]
struct HarnessRunContext {
    pool: sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: String,
    actor: String,
    owner_id: Uuid,
}

struct OwnedHarnessRunCommand {
    context: HarnessRunContext,
    future: HarnessRunFuture,
    spawned: oneshot::Sender<AbortHandle>,
    reaped: oneshot::Sender<()>,
}

enum HarnessRunOwnerCommand {
    Register(OwnedHarnessRunCommand),
    #[cfg(test)]
    Shutdown(oneshot::Sender<()>),
}

#[derive(Default)]
struct HarnessRunOwnerReady {
    ready: AtomicBool,
    notify: Notify,
}

struct HarnessRunOwnerInner {
    sender: mpsc::UnboundedSender<HarnessRunOwnerCommand>,
    owner_id: Uuid,
    ready: Arc<HarnessRunOwnerReady>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone)]
struct HarnessRunOwnerHandle {
    inner: Arc<HarnessRunOwnerInner>,
}

impl HarnessRunOwnerHandle {
    #[cfg(test)]
    fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    async fn wait_ready(&self) {
        while !self.inner.ready.ready.load(Ordering::Acquire) {
            let notified = self.inner.ready.notify.notified();
            if self.inner.ready.ready.load(Ordering::Acquire) {
                break;
            }
            notified.await;
        }
    }

    #[cfg(test)]
    async fn shutdown(&self) -> anyhow::Result<()> {
        let (done_tx, done_rx) = oneshot::channel();
        self.inner
            .sender
            .send(HarnessRunOwnerCommand::Shutdown(done_tx))
            .map_err(|_| anyhow::anyhow!("harness owner shutdown channel closed"))?;
        done_rx
            .await
            .map_err(|_| anyhow::anyhow!("harness owner stopped before shutdown completed"))?;
        let supervisor = self
            .inner
            .supervisor
            .lock()
            .expect("harness owner supervisor lock poisoned")
            .take();
        if let Some(supervisor) = supervisor {
            supervisor
                .await
                .map_err(|error| anyhow::anyhow!("harness owner join failed: {error}"))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct HarnessRunOwnerSlot {
    owner: Mutex<Option<HarnessRunOwnerHandle>>,
    starts: AtomicUsize,
}

impl HarnessRunOwnerSlot {
    fn start(&self, pool: sqlx::PgPool) -> HarnessRunOwnerHandle {
        self.start_with_period(pool, Duration::from_millis(HARNESS_OWNER_TICK_MS))
    }

    fn start_with_period(&self, pool: sqlx::PgPool, period: Duration) -> HarnessRunOwnerHandle {
        let mut owner = self.owner.lock().expect("harness owner slot lock poisoned");
        if let Some(owner) = owner.as_ref() {
            let supervisor_finished = owner
                .inner
                .supervisor
                .lock()
                .expect("harness owner supervisor lock poisoned")
                .as_ref()
                .is_none_or(JoinHandle::is_finished);
            if !supervisor_finished {
                return owner.clone();
            }
        }

        let (sender, receiver) = mpsc::unbounded_channel();
        let ready = Arc::new(HarnessRunOwnerReady::default());
        let supervisor_ready = Arc::clone(&ready);
        let owner_id = harness_process_owner_id();
        let supervisor = tokio::spawn(run_harness_owner(
            pool,
            owner_id,
            period,
            receiver,
            supervisor_ready,
        ));
        let handle = HarnessRunOwnerHandle {
            inner: Arc::new(HarnessRunOwnerInner {
                sender,
                owner_id,
                ready,
                supervisor: Mutex::new(Some(supervisor)),
            }),
        };
        self.starts.fetch_add(1, Ordering::Release);
        *owner = Some(handle.clone());
        handle
    }

    #[cfg(test)]
    fn started_supervisor_count(&self) -> usize {
        self.starts.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
struct HarnessRunRegistration {
    abort_handle: AbortHandle,
    reaped: oneshot::Receiver<()>,
}

async fn reconcile_owner_failure(
    context: &HarnessRunContext,
    diagnostic: &str,
    receipt_code: &'static str,
) -> anyhow::Error {
    match fail_owned_harness_run(
        &context.pool,
        context.task_id,
        context.company_id,
        context.run_id,
        &context.backend,
        context.owner_id,
        &context.actor,
        HarnessReceiptFailure::Stable(receipt_code),
    )
    .await
    {
        Ok(()) => anyhow::anyhow!(diagnostic.to_string()),
        Err(sqlx::Error::RowNotFound) => {
            anyhow::anyhow!("{diagnostic}; run was no longer in the exact running state")
        }
        Err(error) => {
            anyhow::anyhow!("{diagnostic}; atomic execution_error finalization failed: {error}")
        }
    }
}

async fn register_owned_harness_run(
    owner: &HarnessRunOwnerHandle,
    context: HarnessRunContext,
    future: HarnessRunFuture,
) -> anyhow::Result<HarnessRunRegistration> {
    if context.owner_id != owner.inner.owner_id {
        return Err(reconcile_owner_failure(
            &context,
            "harness owner registration failed: owner identity mismatch",
            "harness_owner_identity_mismatch",
        )
        .await);
    }
    let failure_context = context.clone();
    let (spawned_tx, spawned_rx) = oneshot::channel();
    let (reaped_tx, reaped_rx) = oneshot::channel();
    let command = HarnessRunOwnerCommand::Register(OwnedHarnessRunCommand {
        context,
        future,
        spawned: spawned_tx,
        reaped: reaped_tx,
    });
    if owner.inner.sender.send(command).is_err() {
        return Err(reconcile_owner_failure(
            &failure_context,
            "harness owner registration failed: supervisor channel closed",
            "harness_owner_registration_failed",
        )
        .await);
    }
    let abort_handle = match spawned_rx.await {
        Ok(abort_handle) => abort_handle,
        Err(_) => {
            return Err(reconcile_owner_failure(
                &failure_context,
                "harness owner registration failed before child ownership was acknowledged",
                "harness_owner_registration_failed",
            )
            .await);
        }
    };
    Ok(HarnessRunRegistration {
        abort_handle,
        reaped: reaped_rx,
    })
}

async fn reconcile_join_failure(
    context: HarnessRunContext,
    diagnostic: String,
    receipt_code: &'static str,
) {
    let error = reconcile_owner_failure(&context, &diagnostic, receipt_code).await;
    tracing::error!(
        target: "hsm.execution_controller",
        company_id = %context.company_id,
        task_id = %context.task_id,
        run_id = %context.run_id,
        backend = %context.backend,
        error = %error,
        "owned harness child required reconciliation"
    );
}

async fn process_harness_join(
    joined: Result<(tokio::task::Id, anyhow::Result<()>), JoinError>,
    contexts: &mut HashMap<tokio::task::Id, (HarnessRunContext, oneshot::Sender<()>, AbortHandle)>,
) {
    match joined {
        Ok((task_id, Ok(()))) => {
            if let Some((_context, reaped, _abort_handle)) = contexts.remove(&task_id) {
                let _send_result = reaped.send(());
            }
        }
        Ok((task_id, Err(error))) => {
            if let Some((context, reaped, _abort_handle)) = contexts.remove(&task_id) {
                reconcile_join_failure(
                    context,
                    format!("owned harness worker returned error: {error}"),
                    "harness_worker_failed",
                )
                .await;
                let _send_result = reaped.send(());
            }
        }
        Err(error) => {
            let task_id = error.id();
            if let Some((context, reaped, _abort_handle)) = contexts.remove(&task_id) {
                let failure_kind = if error.is_cancelled() {
                    "cancelled"
                } else if error.is_panic() {
                    "panicked"
                } else {
                    "failed to join"
                };
                let receipt_code = match failure_kind {
                    "cancelled" => "harness_worker_cancelled",
                    "panicked" => "harness_worker_panicked",
                    _ => "harness_worker_join_failed",
                };
                reconcile_join_failure(
                    context,
                    format!("owned harness worker {failure_kind}: {error}"),
                    receipt_code,
                )
                .await;
                let _send_result = reaped.send(());
            }
        }
    }
}

async fn abort_and_reap_harness_children(
    children: &mut JoinSet<anyhow::Result<()>>,
    contexts: &mut HashMap<tokio::task::Id, (HarnessRunContext, oneshot::Sender<()>, AbortHandle)>,
) {
    children.abort_all();
    while let Some(joined) = children.join_next_with_id().await {
        process_harness_join(joined, contexts).await;
    }
}

fn apply_harness_lease_renewal_result(
    abort_handle: &AbortHandle,
    result: Result<(), sqlx::Error>,
) -> Result<bool, sqlx::Error> {
    match result {
        Ok(()) => Ok(false),
        Err(sqlx::Error::RowNotFound) => {
            abort_handle.abort();
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

async fn for_each_bounded<I, F, Fut>(items: I, concurrency: usize, operation: F)
where
    I: IntoIterator,
    F: FnMut(I::Item) -> Fut,
    Fut: Future<Output = ()>,
{
    assert!(
        concurrency > 0,
        "bounded work requires positive concurrency"
    );
    futures_util::stream::iter(items)
        .for_each_concurrent(Some(concurrency), operation)
        .await;
}

async fn run_harness_owner(
    pool: sqlx::PgPool,
    owner_id: Uuid,
    period: Duration,
    mut receiver: mpsc::UnboundedReceiver<HarnessRunOwnerCommand>,
    ready: Arc<HarnessRunOwnerReady>,
) {
    if let Err(error) = reconcile_expired_harness_runs(&pool).await {
        tracing::error!(
            target: "hsm.execution_controller",
            %owner_id,
            error = %error,
            "harness owner startup reconciliation failed"
        );
    }
    ready.ready.store(true, Ordering::Release);
    ready.notify.notify_waiters();

    let mut children: JoinSet<anyhow::Result<()>> = JoinSet::new();
    let mut contexts: HashMap<
        tokio::task::Id,
        (HarnessRunContext, oneshot::Sender<()>, AbortHandle),
    > = HashMap::new();
    let mut ticker = tokio::time::interval(period);

    loop {
        tokio::select! {
            command = receiver.recv() => {
                match command {
                    Some(HarnessRunOwnerCommand::Register(command)) => {
                        let abort_handle = children.spawn(command.future);
                        let task_id = abort_handle.id();
                        contexts.insert(task_id, (command.context, command.reaped, abort_handle.clone()));
                        let _send_result = command.spawned.send(abort_handle);
                    }
                    #[cfg(test)]
                    Some(HarnessRunOwnerCommand::Shutdown(done)) => {
                        receiver.close();
                        abort_and_reap_harness_children(&mut children, &mut contexts).await;
                        let _send_result = done.send(());
                        return;
                    }
                    None => {
                        abort_and_reap_harness_children(&mut children, &mut contexts).await;
                        return;
                    }
                }
            }
            joined = children.join_next_with_id(), if !children.is_empty() => {
                if let Some(joined) = joined {
                    process_harness_join(joined, &mut contexts).await;
                }
            }
            _ = ticker.tick() => {
                let active: Vec<(HarnessRunContext, AbortHandle)> = contexts
                    .values()
                    .map(|(context, _, abort_handle)| (context.clone(), abort_handle.clone()))
                    .collect();
                for_each_bounded(active, HARNESS_LEASE_RENEWAL_CONCURRENCY, |(context, abort_handle)| async move {
                    let renewal = renew_harness_run_lease(
                        &context.pool,
                        context.task_id,
                        context.company_id,
                        context.run_id,
                        &context.backend,
                        context.owner_id,
                    ).await;
                    match apply_harness_lease_renewal_result(&abort_handle, renewal) {
                        Ok(false) => {}
                        Ok(true) => tracing::warn!(
                            target: "hsm.execution_controller",
                            company_id = %context.company_id,
                            task_id = %context.task_id,
                            run_id = %context.run_id,
                            backend = %context.backend,
                            "harness owner lost its exact lease; aborting matching child"
                        ),
                        Err(error) => tracing::error!(
                            target: "hsm.execution_controller",
                            company_id = %context.company_id,
                            task_id = %context.task_id,
                            run_id = %context.run_id,
                            error = %error,
                            "harness owner heartbeat failed"
                        ),
                    }
                }).await;
                if let Err(error) = reconcile_expired_harness_runs(&pool).await {
                    tracing::error!(
                        target: "hsm.execution_controller",
                        %owner_id,
                        error = %error,
                        "periodic harness lease reconciliation failed"
                    );
                }
            }
        }
    }
}

fn global_harness_run_owner(pool: sqlx::PgPool) -> HarnessRunOwnerHandle {
    HARNESS_RUN_OWNER_SLOT
        .get_or_init(HarnessRunOwnerSlot::default)
        .start(pool)
}

pub fn start_execution_controller_supervisor(state: ConsoleState) {
    let Some(pool) = state.company_db else {
        tracing::warn!(
            target: "hsm.execution_controller",
            "harness execution supervisor not started because Company OS database is disabled"
        );
        return;
    };
    let owner = global_harness_run_owner(pool);
    tracing::info!(
        target: "hsm.execution_controller",
        owner_id = %owner.inner.owner_id,
        "harness execution supervisor started"
    );
}

/// Registered execution backend (env + runtime daemons).
#[derive(Clone, Debug, Serialize)]
pub struct ExecutionBackendInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub available: bool,
    pub endpoint: Option<String>,
    pub notes: Option<String>,
}

fn parse_harness_base_url(raw: &str) -> anyhow::Result<Url> {
    let raw = raw.trim();
    let authority = raw
        .split_once("://")
        .map(|(_, authority)| authority)
        .ok_or_else(|| anyhow::anyhow!("invalid harness base URL configuration"))?;
    if authority.starts_with('/') {
        anyhow::bail!("harness base URL must include an explicit host");
    }
    let url =
        Url::parse(raw).map_err(|_| anyhow::anyhow!("invalid harness base URL configuration"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        anyhow::bail!("harness base URL must use HTTP(S) and include a host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        anyhow::bail!("harness base URL must not include user information");
    }
    if url.query().is_some() || url.fragment().is_some() {
        anyhow::bail!("harness base URL must not include a query or fragment");
    }
    Ok(url)
}

/// Why `claude_harness` / `ax_harness` task execution answers 410. Shared with
/// the runtime console so the lane status cannot claim a usable sidecar lane.
pub(crate) const LEGACY_HARNESS_REFUSAL: &str =
    "legacy harness execution is isolated from Company task settlement";

fn harness_endpoint_url(base: &Url, backend: &str) -> anyhow::Result<Url> {
    let segment = match backend {
        "claude_harness" => "run",
        "ax_harness" => "run-ax",
        _ => anyhow::bail!("unsupported harness backend"),
    };
    let mut base_directory = base.clone();
    let normalized_path = format!("{}/", base.path().trim_end_matches('/'));
    base_directory.set_path(&normalized_path);
    base_directory
        .join(segment)
        .map_err(|_| anyhow::anyhow!("failed to construct harness endpoint"))
}

pub fn list_backends() -> Vec<ExecutionBackendInfo> {
    vec![
        ExecutionBackendInfo {
            id: HSM_NATIVE_WORKER_ID.to_string(),
            label: "HSM native worker".to_string(),
            kind: "in_process".to_string(),
            available: true,
            endpoint: None,
            notes: Some(
                "POST /api/company/tasks/:id/execute-worker (default; native_hermes is accepted only for historical compatibility)"
                    .to_string(),
            ),
        },
        ExecutionBackendInfo {
            id: "rlm_repl".to_string(),
            label: "RLM REPL (executor + Company OS tools)".to_string(),
            kind: "executor_typescript".to_string(),
            available: true,
            endpoint: Some(format!(
                "{}/execute",
                std::env::var("HSM_EXECUTOR_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
                    .trim_end_matches('/')
            )),
            notes: Some(
                "POST /api/company/tasks/:id/execute-worker with backend=rlm_repl".to_string(),
            ),
        },
        ExecutionBackendInfo {
            id: "remote_daemon".to_string(),
            label: "Remote hsm-daemon (retired)".to_string(),
            kind: "retired".to_string(),
            available: false,
            endpoint: None,
            notes: Some(
                "Remote host execution is unavailable until it enters the canonical governed worker/external-adapter protocol"
                    .to_string(),
            ),
        },
    ]
}

#[derive(Debug, Deserialize)]
pub struct ControlledExecuteBody {
    /// `hsm_native_worker` | `rlm_repl` (native_hermes is a legacy alias)
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub skill_slug: Option<String>,
    #[serde(default)]
    pub ralph_iterations: Option<u8>,
    #[serde(default)]
    pub risk_level: Option<String>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/execution/registry",
            axum::routing::get(get_execution_registry),
        )
        .route(
            "/api/company/tasks/:task_id/execute",
            axum::routing::post(post_controlled_execute),
        )
        .route(
            company_os_api::http::EXECUTOR_ELICITATION_RESPONSE_PATH,
            axum::routing::post(post_executor_elicitation_response),
        )
}

/// `dispatch_state` of a pending elicitation whose response a human decided
/// and Company OS is delivering to the executor. Set in the claim transaction;
/// an item carrying any `dispatch_state` is never dispatched again.
const ELICITATION_DISPATCHING: &str = "dispatching";
/// `dispatch_state` of a claimed elicitation whose delivery or settlement
/// could not be proven. An operator reconciles it; nothing replays it.
const ELICITATION_REQUIRES_RECONCILIATION: &str = "requires_reconciliation";

fn elicitation_error(
    status: StatusCode,
    code: &'static str,
    message: &str,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": message, "code": code, "reason_code": code })),
    )
}

fn pending_interaction_items(meta: &Value) -> Vec<Value> {
    meta.get("pending_interactions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn is_pending_elicitation(item: &Value, resume_token: &str) -> bool {
    item.get("kind").and_then(Value::as_str) == Some("elicitation")
        && item.get("resume_token").and_then(Value::as_str) == Some(resume_token)
}

fn elicitation_dispatch_claimed_by(item: &Value, claim_receipt_id: Uuid) -> bool {
    item.get("dispatch_claim_receipt_id")
        .and_then(Value::as_str)
        == Some(claim_receipt_id.to_string().as_str())
}

/// The executor endpoint and control credential for one resume token. Resolved
/// before the claim commits, so a misconfigured host refuses without leaving
/// the pending item claimed.
fn executor_elicitation_target(
    resume_token: &str,
) -> Result<(Url, String), (StatusCode, Json<Value>)> {
    let control_token = std::env::var("HSM_EXECUTOR_CONTROL_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor control is not configured" })),
            )
        })?;
    let base_raw =
        std::env::var("HSM_EXECUTOR_URL").unwrap_or_else(|_| "http://127.0.0.1:3849".to_string());
    let mut endpoint =
        Url::parse(&format!("{}/", base_raw.trim_end_matches('/'))).map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor URL configuration is invalid" })),
            )
        })?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "executor URL configuration is invalid" })),
        ));
    }
    endpoint
        .path_segments_mut()
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor URL cannot accept a path" })),
            )
        })?
        .extend(["elicit", "respond", resume_token]);
    Ok((endpoint, control_token))
}

/// What the claim transaction committed: the revalidated human, the run's
/// task, and the receipt that names this one dispatch.
struct ElicitationDispatchClaim {
    actor: String,
    governance: Value,
    task_id: Option<Uuid>,
    claim_receipt_id: Uuid,
}

/// One tenant transaction: the canonical authority lock, revalidation of the
/// same device-authorized human owner or admin, the run row lock, the one-shot
/// claim on the pending item, and its receipt. Executor I/O happens only after
/// this commits.
async fn claim_executor_elicitation_dispatch_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    action: &str,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<ElicitationDispatchClaim, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation claim", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    // The central guard checked the role before it released its connection.
    // Read it again under this lock so a demotion in between cannot decide.
    let authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| super::db_err("elicitation human authority", error))?
    .ok_or_else(super::tool_call_approvals::human_membership_required)?;
    if !super::agent_oversight::role_is_owner_or_admin(&authority.role) {
        return Err(elicitation_error(
            StatusCode::FORBIDDEN,
            "approval_owner_or_admin_required",
            "an owner or admin human membership is required for this decision",
        ));
    }
    let current: Option<(Option<Uuid>, sqlx::types::Json<Value>)> = sqlx::query_as(
        "SELECT task_id,meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("elicitation run lookup", error))?;
    let Some((task_id, meta)) = current else {
        return Err(elicitation_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "agent run not found",
        ));
    };
    let mut pending = pending_interaction_items(&meta.0);
    let Some(position) = pending
        .iter()
        .position(|item| is_pending_elicitation(item, resume_token))
    else {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_not_pending",
            "elicitation is not pending for this company run",
        ));
    };
    if pending[position]
        .get("dispatch_state")
        .is_some_and(|state| !state.is_null())
    {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_already_dispatched",
            "this elicitation response was already dispatched or needs reconciliation",
        ));
    }
    let claim_receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "run_elicitation_dispatch_claimed",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": task_id,
            "elicitation_execution_id": resume_token,
            "action": action,
            "decider_membership_id": authority.membership_id,
            "decider_role": authority.role,
        }),
        &governance,
    )
    .await?;
    pending[position]["dispatch_state"] = json!(ELICITATION_DISPATCHING);
    pending[position]["dispatch_claim_receipt_id"] = json!(claim_receipt_id.to_string());
    pending[position]["dispatch_action"] = json!(action);
    sqlx::query("UPDATE agent_runs SET meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2")
        .bind(run_id)
        .bind(company_id)
        .bind(sqlx::types::Json(
            json!({ "pending_interactions": pending }),
        ))
        .execute(&mut *tx)
        .await
        .map_err(|error| super::db_err("elicitation claim", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation claim commit", error))?;
    Ok(ElicitationDispatchClaim {
        actor,
        governance,
        task_id,
        claim_receipt_id,
    })
}

/// Why a committed claim could not be shown delivered.
struct ElicitationDeliveryFailure {
    reason: &'static str,
    executor_status: Option<u16>,
}

async fn deliver_executor_elicitation_response(
    endpoint: Url,
    control_token: String,
    payload: &Value,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<(), ElicitationDeliveryFailure> {
    let response = reqwest::Client::new()
        .post(endpoint)
        .bearer_auth(control_token)
        .json(payload)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(
                target: "hsm.execution_controller",
                company_id = %company_id,
                run_id = %run_id,
                error = %error,
                "executor elicitation response failed"
            );
            ElicitationDeliveryFailure {
                reason: "executor_unreachable",
                executor_status: None,
            }
        })?;
    if !response.status().is_success() {
        return Err(ElicitationDeliveryFailure {
            reason: "executor_rejected",
            executor_status: Some(response.status().as_u16()),
        });
    }
    Ok(())
}

/// Second transaction, after the executor accepted: remove the item, move the
/// run's human-wait state, and append the settlement receipt. It takes the run
/// row lock but not the authority lock and does not revalidate the decider:
/// the decision was authorized and receipted when the claim committed and the
/// executor has applied it, so a later revocation or safe mode must not be
/// able to strand an effect that already happened. The claim id fences it to
/// exactly the dispatch this request made.
async fn settle_executor_elicitation_delivery_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    action: &str,
    claim: &ElicitationDispatchClaim,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation settlement", error))?;
    let meta: Option<sqlx::types::Json<Value>> =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation settlement lookup", error))?;
    let meta = meta.map(|meta| meta.0).unwrap_or(Value::Null);
    let mut pending = pending_interaction_items(&meta);
    let Some(position) = pending.iter().position(|item| {
        is_pending_elicitation(item, resume_token)
            && item.get("dispatch_state").and_then(Value::as_str) == Some(ELICITATION_DISPATCHING)
            && elicitation_dispatch_claimed_by(item, claim.claim_receipt_id)
    }) else {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_reconciliation_required",
            "the dispatched elicitation changed before settlement",
        ));
    };
    pending.remove(position);
    let loop_state = meta
        .get("loop_state")
        .and_then(Value::as_str)
        .unwrap_or("running");
    let next_loop = if pending.is_empty()
        && matches!(
            loop_state,
            "waiting_approval" | "waiting_elicitation" | "checkpointed"
        ) {
        "resuming"
    } else {
        loop_state
    }
    .to_string();
    let needs_human = !pending.is_empty();
    let summary = if action == "decline" {
        "Elicitation declined"
    } else {
        "Elicitation response delivered"
    };
    sqlx::query(
        "UPDATE agent_runs SET summary=$4, meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(sqlx::types::Json(json!({
        "pending_interactions": pending,
        "needs_human": needs_human,
        "loop_state": next_loop,
        "pending_elicitation_checkpoint": Value::Null,
    })))
    .bind(summary)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("elicitation settlement state", error))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &claim.actor,
        "run_elicitation_response_delivered",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": claim.task_id,
            "elicitation_execution_id": resume_token,
            "action": action,
            "claim_receipt_id": claim.claim_receipt_id,
            "loop_state": next_loop,
            "needs_human": needs_human,
        }),
        &claim.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation settlement commit", error))?;
    Ok(json!({
        "ok": true,
        "kind": "elicitation",
        "action": action,
        "run_id": run_id,
        "loop_state": next_loop,
        "needs_human": needs_human,
        "pending_interactions": pending,
        "claim_receipt_id": claim.claim_receipt_id,
        "receipt_event_id": receipt_id,
    }))
}

/// A claimed dispatch that cannot be shown delivered and settled: mark the item
/// `requires_reconciliation` (it stays pending, so the run still needs a human)
/// and append the receipt.
async fn mark_executor_elicitation_for_reconciliation_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    claim: &ElicitationDispatchClaim,
    reason: &str,
    executor_status: Option<u16>,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation reconciliation", error))?;
    let meta: Option<sqlx::types::Json<Value>> =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation reconciliation lookup", error))?;
    let mut pending = pending_interaction_items(&meta.map(|meta| meta.0).unwrap_or(Value::Null));
    let claimed = pending.iter().position(|item| {
        is_pending_elicitation(item, resume_token)
            && elicitation_dispatch_claimed_by(item, claim.claim_receipt_id)
    });
    if let Some(position) = claimed {
        pending[position]["dispatch_state"] = json!(ELICITATION_REQUIRES_RECONCILIATION);
        pending[position]["reconciliation_reason"] = json!(reason);
        sqlx::query("UPDATE agent_runs SET meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2")
            .bind(run_id)
            .bind(company_id)
            .bind(sqlx::types::Json(
                json!({ "pending_interactions": pending, "needs_human": true }),
            ))
            .execute(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation reconciliation state", error))?;
    }
    super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &claim.actor,
        "run_elicitation_requires_reconciliation",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": claim.task_id,
            "elicitation_execution_id": resume_token,
            "claim_receipt_id": claim.claim_receipt_id,
            "reason": reason,
            "executor_status": executor_status,
            "item_marked": claimed.is_some(),
        }),
        &claim.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation reconciliation commit", error))
}

/// Best-effort wrapper: if the marker cannot be written either, the item keeps
/// its `dispatching` claim, which also refuses every replay.
async fn mark_executor_elicitation_for_reconciliation(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    claim: &ElicitationDispatchClaim,
    reason: &str,
    executor_status: Option<u16>,
) {
    if let Err((_, body)) = mark_executor_elicitation_for_reconciliation_tx(
        pool,
        company_id,
        run_id,
        resume_token,
        claim,
        reason,
        executor_status,
    )
    .await
    {
        tracing::error!(
            target: "hsm.execution_controller",
            company_id = %company_id,
            run_id = %run_id,
            claim_receipt_id = %claim.claim_receipt_id,
            error = %body.0,
            "elicitation reconciliation marker failed; the dispatching claim still refuses replay"
        );
    }
}

/// Ledger a 4xx refusal of this route as a reason-coded governance receipt,
/// then hand the refusal back unchanged. The receipt is evidence, not control
/// flow; 5xx results are server failures and are not refusals.
async fn record_elicitation_refusal(
    st: &ConsoleState,
    company_id: Uuid,
    actor: &str,
    run_id: Uuid,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    if refusal.0.is_client_error() {
        super::http_worker::record_governance_refusal(
            st,
            company_id,
            actor,
            "run_elicitation_response_refused",
            "agent_run",
            run_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
    }
    refusal
}

/// A human owner or admin answers one pending executor elicitation, once.
///
/// Admission is the human-approval lane: a principal that only holds tasks
/// scope (an agent or a CLI session) is refused by the central guard. The
/// claim commits with its receipt before the executor is called; settlement
/// writes a second receipt. A claimed item is never dispatched again.
async fn post_executor_elicitation_response(
    State(st): State<ConsoleState>,
    Path((company_id, run_id, resume_token)): Path<(Uuid, Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<company_os_api::ExecutorElicitationResponseRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let action = match body.action {
        company_os_api::ExecutorElicitationAction::Accept => "accept",
        company_os_api::ExecutorElicitationAction::Decline => "decline",
    };
    let mut payload = json!({ "action": action });
    if let Some(text) = body.response_text.map(|value| value.trim().to_string()) {
        if !text.is_empty() {
            payload["content"] = json!({ "text": text });
        }
    }
    if resume_token.is_empty()
        || resume_token.len() > 128
        || resume_token.chars().any(char::is_control)
    {
        let refusal = elicitation_error(
            StatusCode::BAD_REQUEST,
            "run_interaction_invalid",
            "invalid resume token",
        );
        return Err(
            record_elicitation_refusal(&st, company_id, &admission.actor, run_id, refusal).await,
        );
    }
    if let Err(refusal) = admission.require_company(company_id) {
        return Err(
            record_elicitation_refusal(&st, company_id, &admission.actor, run_id, refusal).await,
        );
    }
    let (endpoint, control_token) = executor_elicitation_target(&resume_token)?;
    let claim = match claim_executor_elicitation_dispatch_tx(
        pool,
        company_id,
        run_id,
        &resume_token,
        action,
        &headers,
        &admission,
    )
    .await
    {
        Ok(claim) => claim,
        Err(refusal) => {
            return Err(record_elicitation_refusal(
                &st,
                company_id,
                &admission.actor,
                run_id,
                refusal,
            )
            .await);
        }
    };

    if let Err(failure) =
        deliver_executor_elicitation_response(endpoint, control_token, &payload, company_id, run_id)
            .await
    {
        mark_executor_elicitation_for_reconciliation(
            pool,
            company_id,
            run_id,
            &resume_token,
            &claim,
            failure.reason,
            failure.executor_status,
        )
        .await;
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "executor elicitation response could not be confirmed; it will not be replayed",
                "code": "run_interaction_reconciliation_required",
                "reason_code": failure.reason,
                "executor_status": failure.executor_status,
                "claim_receipt_id": claim.claim_receipt_id,
            })),
        ));
    }

    match settle_executor_elicitation_delivery_tx(
        pool,
        company_id,
        run_id,
        &resume_token,
        action,
        &claim,
    )
    .await
    {
        Ok(settled) => Ok(Json(settled)),
        Err((status, body)) => {
            tracing::error!(
                target: "hsm.execution_controller",
                company_id = %company_id,
                run_id = %run_id,
                status = %status,
                error = %body.0,
                "executor accepted the elicitation response but settlement failed"
            );
            mark_executor_elicitation_for_reconciliation(
                pool,
                company_id,
                run_id,
                &resume_token,
                &claim,
                "settlement_failed",
                None,
            )
            .await;
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "the executor accepted the response but the run could not be settled; it will not be replayed",
                    "code": "run_interaction_reconciliation_required",
                    "reason_code": "settlement_failed",
                    "claim_receipt_id": claim.claim_receipt_id,
                })),
            ))
        }
    }
}

async fn get_execution_registry(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut backends = list_backends();
    if let Some(ref pool) = st.company_db {
        #[derive(sqlx::FromRow)]
        struct DaemonRow {
            device_id: String,
            agent_ref: String,
            execution_backend: Option<String>,
            execution_endpoint: Option<String>,
            status: String,
        }
        if let Ok(rows) = sqlx::query_as::<_, DaemonRow>(
            r#"SELECT device_id, agent_ref, execution_backend, execution_endpoint, status
               FROM runtime_daemons
               WHERE status IN ('online', 'idle')
               ORDER BY last_heartbeat_at DESC
               LIMIT 50"#,
        )
        .fetch_all(pool)
        .await
        {
            for d in rows {
                backends.push(ExecutionBackendInfo {
                    id: format!("daemon:{}:{}", d.device_id, d.agent_ref),
                    label: format!("Daemon {} ({})", d.agent_ref, d.device_id),
                    kind: d
                        .execution_backend
                        .unwrap_or_else(|| "remote_daemon".to_string()),
                    available: false,
                    endpoint: d.execution_endpoint,
                    notes: Some(format!(
                        "status={}; presence-only registration; remote execution retired",
                        d.status
                    )),
                });
            }
        }
    }
    Ok(Json(json!({ "backends": backends })))
}

async fn post_controlled_execute(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ControlledExecuteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut admission_tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution admission failed: {error}") })),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut admission_tx,
        admission.company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (admitted_actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut admission_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let admitted_task: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(admission.company_id)
    .fetch_optional(&mut *admission_tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution task lookup failed: {error}") })),
        )
    })?;
    if admitted_task.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut admission_tx,
        admission.company_id,
        &admitted_actor,
        "controlled_execution_requested",
        "task",
        &task_id.to_string(),
        json!({"requested_backend": body.backend.as_deref()}),
        &governance,
    )
    .await?;
    admission_tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution admission failed: {error}") })),
        )
    })?;

    let backend = body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            if raw.eq_ignore_ascii_case("default") {
                HSM_NATIVE_WORKER_ID.to_string()
            } else {
                canonical_execution_backend(raw)
                    .map(str::to_string)
                    .unwrap_or_else(|| raw.to_ascii_lowercase())
            }
        })
        .unwrap_or_else(|| HSM_NATIVE_WORKER_ID.to_string());

    match backend.as_str() {
        value if value == HSM_NATIVE_WORKER_ID => {
            // Delegate to existing execute-worker handler via internal JSON shape.
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                prepared_knowledge: None,
                trace_skill_candidate: None,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: Some(HSM_NATIVE_WORKER_ID.to_string()),
                worker_lane: None,
                resume_if_stale: false,
                host_model_binding: None,
            };
            let out = super::http_worker::post_execute_task_worker_with_admission(
                &st,
                task_id,
                &headers,
                &admission,
                worker_body,
            )
            .await?;
            Ok(Json(json!({
                "backend": HSM_NATIVE_WORKER_ID,
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "rlm_repl" | "rlm" | "repl" => {
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                prepared_knowledge: None,
                trace_skill_candidate: None,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: Some("rlm_repl".to_string()),
                worker_lane: None,
                resume_if_stale: false,
                host_model_binding: None,
            };
            let out = super::http_worker::post_execute_task_worker_with_admission(
                &st,
                task_id,
                &headers,
                &admission,
                worker_body,
            )
            .await?;
            Ok(Json(json!({
                "backend": "rlm_repl",
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "claude_harness" | "ax_harness" => Err((
            StatusCode::GONE,
            Json(json!({
                "error": LEGACY_HARNESS_REFUSAL,
                "backend": backend,
                "supported": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            })),
        )),
        "remote_daemon" => {
            let refusal = json!({
                "code": "remote_daemon_execution_retired",
                "error": "remote daemon execution is retired because it bypassed the governed worker runtime",
                "backend": "remote_daemon",
                "supported": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            });
            super::http_worker::record_dispatch_refusal(
                &st,
                admission.company_id,
                task_id,
                Some(admitted_actor),
                hsm_agent_runtime::RuntimeSurface::Console,
                StatusCode::GONE,
                &refusal,
                None,
            )
            .await;
            Err((StatusCode::GONE, Json(refusal)))
        }
        other => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("unknown backend: {other}"),
                "allowed": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            })),
        )),
    }
}

fn harness_task_lookup_http_error(task_id: Uuid, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(
        target: "hsm.execution_controller",
        %task_id,
        error = %error,
        "initial harness task lookup failed"
    );
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "failed to load harness task" })),
    )
}

fn harness_start_http_error(task_id: Uuid, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    match error {
        sqlx::Error::RowNotFound => {
            tracing::warn!(
                target: "hsm.execution_controller",
                %task_id,
                error = %sqlx::Error::RowNotFound,
                "guarded harness start did not find the tenant-bound task"
            );
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "task not found" })),
            )
        }
        error => {
            tracing::error!(
                target: "hsm.execution_controller",
                %task_id,
                error = %error,
                "atomic harness start failed"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to start harness execution" })),
            )
        }
    }
}

async fn start_harness_run(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    backend: &str,
    actor: &str,
) -> Result<Uuid, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Task events advance the task sequence and task-first writers can then
    // inspect the run. Acquire the shared task authority before inserting the
    // run so the harness start cannot introduce a run -> task edge.
    execution_log::lock_dispatch_task_before_run_tx(&mut tx, task_id, company_id).await?;
    let owner_id = harness_process_owner_id();
    let (run_id, lease_expires_at_ms): (Uuid, i64) = sqlx::query_as(HARNESS_START_INSERT_SQL)
        .bind(company_id)
        .bind(task_id)
        .bind(backend)
        .bind(owner_id)
        .bind(HARNESS_LEASE_DURATION_MS)
        .bind(super::runtime_composition::SCHEMA)
        .bind(super::runtime_composition::current().digest)
        .fetch_one(&mut *tx)
        .await?;
    super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        None,
    )
    .await?;
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "execution_start",
        actor,
        json!({
            "backend": backend,
            "run_id": run_id,
            "owner_id": owner_id,
            "lease_expires_at_epoch_ms": lease_expires_at_ms,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(run_id)
}

async fn update_owned_harness_run_status_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    status: &str,
) -> Result<(), sqlx::Error> {
    // This lane takes its status from the caller, so it cannot assume the write
    // is terminal. `finished_at` is decided by `RunStatus::is_finished` and bound
    // as $7; an unnameable status is not finished, so a status this lane cannot
    // name never stamps `finished_at` on live work. Callers pass `success` or
    // `error` today — the derivation is what keeps that true if that widens.
    use super::run_status::RunStatus;
    let finished = RunStatus::parse(status).is_some_and(RunStatus::is_finished);
    let updated = sqlx::query(
        r#"UPDATE agent_runs
           SET status = $4, finished_at = CASE WHEN $7::boolean THEN now() ELSE NULL END
           WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
             AND external_system=$5
             AND meta->>'harness_owner_id'=$6"#,
    )
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .bind(status)
    .bind(backend)
    .bind(owner_id.to_string())
    .bind(finished)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    // A settled run is what makes a linked bead correlation stampable, so the
    // reconciler wants to look now rather than at its next interval. Gated on
    // `finished` because a non-terminal status leaves `finished_at` NULL and
    // the reconciler would find nothing to do.
    //
    // This is one of several places that settle a run; the others still reach
    // the reconciler through its backstop. That asymmetry is intended — a wake
    // is an accelerator, and the loop stays a level-triggered sweep that finds
    // every stampable correlation regardless of who woke it.
    if finished {
        if let Err(error) =
            super::work_wake::wake_in_tx(tx, super::work_wake::BEAD_CORRELATION).await
        {
            tracing::warn!(
                target: "hsm_execution_controller",
                %run_id,
                "could not publish a correlation wake for a settled run: {error}"
            );
        }
    }
    Ok(())
}

async fn find_exact_owned_harness_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    sql: &'static str,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    let found = sqlx::query_scalar::<_, Uuid>(sql)
        .bind(run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(backend)
        .bind(owner_id.to_string())
        .fetch_optional(&mut **tx)
        .await?;
    if found.is_none() {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

async fn lock_owned_harness_run_identity_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    find_exact_owned_harness_run_tx(
        tx,
        HARNESS_OWNER_LOCK_SQL,
        task_id,
        company_id,
        run_id,
        backend,
        owner_id,
    )
    .await
}

async fn ensure_owned_harness_run_lease_live_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    find_exact_owned_harness_run_tx(
        tx,
        HARNESS_POST_LOCK_LIVE_LEASE_SQL,
        task_id,
        company_id,
        run_id,
        backend,
        owner_id,
    )
    .await
}

async fn fence_live_owned_harness_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    // Every harness lifecycle writer eventually appends a task event. Match
    // the canonical task -> run order used by native workers and telemetry.
    execution_log::lock_dispatch_task_before_run_tx(tx, task_id, company_id).await?;
    lock_owned_harness_run_identity_tx(tx, task_id, company_id, run_id, backend, owner_id).await?;
    ensure_owned_harness_run_lease_live_tx(tx, task_id, company_id, run_id, backend, owner_id).await
}

async fn append_owned_harness_event(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
    event: Value,
) -> Result<(), sqlx::Error> {
    let event_type = event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("harness_event")
        .to_string();
    let mut tx = pool.begin().await?;
    fence_live_owned_harness_run_tx(&mut tx, task_id, company_id, run_id, backend, owner_id)
        .await?;
    execution_log::append_tx(&mut tx, task_id, company_id, &event_type, actor, event).await?;
    tx.commit().await
}

async fn complete_owned_harness_run(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
    terminal_event: Value,
) -> Result<(), sqlx::Error> {
    let terminal_event_type = terminal_event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("harness_terminal")
        .to_string();
    let mut tx = pool.begin().await?;
    fence_live_owned_harness_run_tx(&mut tx, task_id, company_id, run_id, backend, owner_id)
        .await?;
    update_owned_harness_run_status_tx(
        &mut tx, task_id, company_id, run_id, backend, owner_id, "success",
    )
    .await?;
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        &terminal_event_type,
        actor,
        terminal_event,
    )
    .await?;
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "execution_complete",
        actor,
        json!({ "backend": backend, "run_id": run_id }),
    )
    .await?;
    tx.commit().await
}

enum HarnessReceiptFailure<'a> {
    Run(&'a HarnessRunFailure),
    Stable(&'static str),
}

impl HarnessReceiptFailure<'_> {
    fn code(&self) -> &'static str {
        match self {
            Self::Run(failure) => failure.public_message(),
            Self::Stable(code) => code,
        }
    }
}

#[cfg(test)]
fn harness_execution_error_payload(
    failure: &HarnessRunFailure,
    backend: &str,
    run_id: Uuid,
) -> Value {
    harness_execution_error_payload_code(failure.public_message(), backend, run_id)
}

fn harness_execution_error_payload_code(
    error_code: &'static str,
    backend: &str,
    run_id: Uuid,
) -> Value {
    json!({ "error": error_code, "backend": backend, "run_id": run_id })
}

async fn fail_owned_harness_run(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
    failure: HarnessReceiptFailure<'_>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    fence_live_owned_harness_run_tx(&mut tx, task_id, company_id, run_id, backend, owner_id)
        .await?;
    update_owned_harness_run_status_tx(
        &mut tx, task_id, company_id, run_id, backend, owner_id, "error",
    )
    .await?;
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "execution_error",
        actor,
        harness_execution_error_payload_code(failure.code(), backend, run_id),
    )
    .await?;
    tx.commit().await
}

#[cfg(test)]
async fn complete_harness_run(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    actor: &str,
    terminal_event: Value,
) -> Result<(), sqlx::Error> {
    complete_owned_harness_run(
        pool,
        task_id,
        company_id,
        run_id,
        backend,
        harness_process_owner_id(),
        actor,
        terminal_event,
    )
    .await
}

#[cfg(test)]
async fn fail_harness_run(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    actor: &str,
    error: &'static str,
) -> Result<(), sqlx::Error> {
    fail_owned_harness_run(
        pool,
        task_id,
        company_id,
        run_id,
        backend,
        harness_process_owner_id(),
        actor,
        HarnessReceiptFailure::Stable(error),
    )
    .await
}

async fn renew_owned_harness_run_lease_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    let updated = sqlx::query(
        r#"UPDATE agent_runs
           SET meta = jsonb_set(
               meta,
               '{harness_lease_expires_at_epoch_ms}',
               to_jsonb(
                   (extract(epoch FROM clock_timestamp()) * 1000)::bigint + $6::bigint
               ),
               true
           )
           WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
             AND external_system=$4
             AND meta->>'harness_owner_id'=$5"#,
    )
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .bind(backend)
    .bind(owner_id.to_string())
    .bind(HARNESS_LEASE_DURATION_MS)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

async fn renew_harness_run_lease(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    fence_live_owned_harness_run_tx(&mut tx, task_id, company_id, run_id, backend, owner_id)
        .await?;
    renew_owned_harness_run_lease_tx(&mut tx, task_id, company_id, run_id, backend, owner_id)
        .await?;
    tx.commit().await
}

#[derive(sqlx::FromRow)]
struct ExpiredHarnessRun {
    id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    backend: String,
    owner_id: String,
}

fn expired_harness_run_error_payload(run: &ExpiredHarnessRun) -> Value {
    harness_execution_error_payload_code(
        HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE,
        &run.backend,
        run.id,
    )
}

async fn fail_expired_harness_run(
    pool: &sqlx::PgPool,
    run: &ExpiredHarnessRun,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Reaping also appends an execution_error receipt after changing the run;
    // take the task row first so it cannot deadlock a task-first telemetry
    // writer that is waiting on this run row.
    execution_log::lock_dispatch_task_before_run_tx(&mut tx, run.task_id, run.company_id).await?;
    let updated = sqlx::query(
        r#"UPDATE agent_runs
           SET status='error', finished_at=now()
           WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
             AND external_system=$4
             AND meta->>'harness_owner_id'=$5
             AND jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'
             AND (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                   <= extract(epoch FROM clock_timestamp()) * 1000"#,
    )
    .bind(run.id)
    .bind(run.task_id)
    .bind(run.company_id)
    .bind(&run.backend)
    .bind(&run.owner_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    execution_log::append_tx(
        &mut tx,
        run.task_id,
        run.company_id,
        "execution_error",
        "harness-run-reaper",
        expired_harness_run_error_payload(run),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn reconcile_expired_harness_runs(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    let expired = sqlx::query_as::<_, ExpiredHarnessRun>(
        r#"SELECT id,task_id,company_id,external_system AS backend,
                  meta->>'harness_owner_id' AS owner_id
           FROM agent_runs
           WHERE status='running'
             AND task_id IS NOT NULL
             AND external_system IN ('claude_harness','ax_harness')
             AND jsonb_typeof(meta->'harness_owner_id')='string'
             AND jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'
             AND (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                   <= extract(epoch FROM clock_timestamp()) * 1000
           ORDER BY started_at ASC
           LIMIT 100"#,
    )
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for run in expired {
        if fail_expired_harness_run(pool, &run).await? {
            reconciled += 1;
        }
    }
    Ok(reconciled)
}

async fn drive_harness_run(
    url: &Url,
    payload: &Value,
    control_token: &str,
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
) -> anyhow::Result<()> {
    let stream_result = consume_harness_ndjson(
        url,
        payload,
        control_token,
        pool,
        task_id,
        company_id,
        run_id,
        backend,
        owner_id,
        actor,
    )
    .await;
    settle_harness_stream_result(
        stream_result,
        pool,
        task_id,
        company_id,
        run_id,
        backend,
        owner_id,
        actor,
    )
    .await
}

#[cfg(test)]
async fn settle_harness_response_bytes(
    bytes: &[u8],
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    actor: &str,
) -> anyhow::Result<()> {
    let stream_result =
        persist_harness_ndjson_bytes_for_backend(bytes, pool, task_id, company_id, backend, actor)
            .await
            .map_err(HarnessRunFailure::protocol);
    settle_harness_stream_result(
        stream_result,
        pool,
        task_id,
        company_id,
        run_id,
        backend,
        harness_process_owner_id(),
        actor,
    )
    .await
}

async fn settle_harness_stream_result(
    stream_result: Result<Value, HarnessRunFailure>,
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
) -> anyhow::Result<()> {
    match stream_result {
        Ok(terminal_event) => complete_owned_harness_run(
            pool,
            task_id,
            company_id,
            run_id,
            backend,
            owner_id,
            actor,
            terminal_event,
        )
        .await
        .map_err(|error| anyhow::anyhow!("atomic harness completion failed: {error}")),
        Err(stream_error) => {
            tracing::error!(
                target: "hsm.execution_controller",
                company_id = %company_id,
                task_id = %task_id,
                run_id = %run_id,
                backend,
                failure_class = stream_error.public_message(),
                error = %stream_error,
                "harness stream failed"
            );
            if let Err(receipt_error) = fail_owned_harness_run(
                pool,
                task_id,
                company_id,
                run_id,
                backend,
                owner_id,
                actor,
                HarnessReceiptFailure::Run(&stream_error),
            )
            .await
            {
                return Err(anyhow::anyhow!(
                    "harness stream failed: {}; atomic error finalization failed: {receipt_error}",
                    stream_error.public_message()
                ));
            }
            Err(anyhow::anyhow!(
                "harness stream failed: {}",
                stream_error.public_message()
            ))
        }
    }
}

async fn consume_harness_ndjson(
    url: &Url,
    payload: &Value,
    control_token: &str,
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    backend: &str,
    owner_id: Uuid,
    actor: &str,
) -> Result<Value, HarnessRunFailure> {
    let limits = HarnessStreamLimits::from_env().map_err(HarnessRunFailure::configuration)?;
    let client = reqwest::Client::new();
    let request_started_at = Instant::now();
    let deadlines = HarnessStreamDeadlines::new(
        request_started_at,
        limits.idle_timeout,
        limits.absolute_timeout,
    );
    let response = await_harness_absolute(
        &deadlines,
        "response headers",
        client
            .post(url.clone())
            .bearer_auth(control_token)
            .json(payload)
            .send(),
    )
    .await
    .map_err(HarnessRunFailure::timeout)?
    .map_err(HarnessRunFailure::from_reqwest)?;
    let response = response
        .error_for_status()
        .map_err(HarnessRunFailure::from_reqwest)?;

    consume_bounded_harness_stream_from(
        response.bytes_stream(),
        backend,
        limits,
        request_started_at,
        move |event| async move {
            append_owned_harness_event(
                pool, task_id, company_id, run_id, backend, owner_id, actor, event,
            )
            .await?;
            Ok(())
        },
    )
    .await
}

#[cfg(test)]
async fn consume_bounded_harness_stream<S, E, Persist, PersistFuture>(
    stream: S,
    backend: &str,
    limits: HarnessStreamLimits,
    persist_event: Persist,
) -> Result<Value, HarnessRunFailure>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::fmt::Display,
    Persist: FnMut(Value) -> PersistFuture,
    PersistFuture: Future<Output = anyhow::Result<()>>,
{
    consume_bounded_harness_stream_from(stream, backend, limits, Instant::now(), persist_event)
        .await
}

async fn consume_bounded_harness_stream_from<S, E, Persist, PersistFuture>(
    stream: S,
    backend: &str,
    limits: HarnessStreamLimits,
    request_started_at: Instant,
    mut persist_event: Persist,
) -> Result<Value, HarnessRunFailure>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::fmt::Display,
    Persist: FnMut(Value) -> PersistFuture,
    PersistFuture: Future<Output = anyhow::Result<()>>,
{
    let mut framer = HarnessNdjsonFramer::new(limits);
    let mut admission =
        HarnessTerminalAdmission::new(backend).map_err(HarnessRunFailure::protocol)?;
    let mut terminal_event = None;
    let mut deadlines = HarnessStreamDeadlines::new(
        request_started_at,
        limits.idle_timeout,
        limits.absolute_timeout,
    );
    futures_util::pin_mut!(stream);

    loop {
        let remaining = deadlines
            .remaining(Instant::now())
            .map_err(HarnessRunFailure::timeout)?;
        let next = match tokio::time::timeout(remaining, stream.next()).await {
            Ok(next) => next,
            Err(_) => {
                return Err(HarnessRunFailure::timeout(
                    deadlines.elapsed_error(Instant::now()),
                ));
            }
        };
        let chunk = match next {
            Some(Ok(chunk)) => chunk,
            Some(Err(error)) => {
                return Err(HarnessRunFailure::transport(anyhow::anyhow!(
                    "harness response stream failed: {error}"
                )));
            }
            None => break,
        };
        if chunk.iter().any(|byte| !byte.is_ascii_whitespace()) {
            deadlines.note_progress(Instant::now());
        }
        for piece in chunk.split_inclusive(|byte| *byte == b'\n') {
            for event in framer
                .push_chunk(piece)
                .map_err(HarnessRunFailure::protocol)?
            {
                let is_terminal = event.get("event_type").and_then(Value::as_str)
                    == Some(admission.expected_terminal);
                admission
                    .observe(&event)
                    .map_err(HarnessRunFailure::protocol)?;
                if is_terminal {
                    terminal_event = Some(event);
                } else {
                    await_harness_absolute(&deadlines, "proof persistence", persist_event(event))
                        .await
                        .map_err(HarnessRunFailure::timeout)?
                        .map_err(HarnessRunFailure::persistence)?;
                }
            }
        }
    }

    for event in framer.finish().map_err(HarnessRunFailure::protocol)? {
        let is_terminal =
            event.get("event_type").and_then(Value::as_str) == Some(admission.expected_terminal);
        admission
            .observe(&event)
            .map_err(HarnessRunFailure::protocol)?;
        if is_terminal {
            terminal_event = Some(event);
        } else {
            await_harness_absolute(&deadlines, "proof persistence", persist_event(event))
                .await
                .map_err(HarnessRunFailure::timeout)?
                .map_err(HarnessRunFailure::persistence)?;
        }
    }
    admission.finish().map_err(HarnessRunFailure::protocol)?;
    Ok(terminal_event.expect("successful admission records its terminal event"))
}

#[cfg(test)]
async fn persist_harness_ndjson_bytes(
    bytes: &[u8],
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
) -> anyhow::Result<()> {
    let mut persisted_events = 0_usize;
    for (frame_index, line) in bytes.split(|b| b == &b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let v: Value = serde_json::from_slice(line).map_err(|error| {
            anyhow::anyhow!("invalid harness NDJSON frame {}: {error}", frame_index + 1)
        })?;
        let event_type = v
            .get("event_type")
            .and_then(|x| x.as_str())
            .unwrap_or("harness_event")
            .to_string();
        execution_log::append(pool, task_id, company_id, &event_type, actor, v).await?;
        persisted_events += 1;
    }
    if persisted_events == 0 {
        anyhow::bail!("no harness NDJSON events in successful response");
    }
    Ok(())
}

#[cfg(test)]
async fn persist_harness_ndjson_bytes_for_backend(
    bytes: &[u8],
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    backend: &str,
    actor: &str,
) -> anyhow::Result<Value> {
    let mut admission = HarnessTerminalAdmission::new(backend)?;
    let mut observed_events = 0_usize;
    let mut terminal_event = None;
    for (frame_index, line) in bytes.split(|byte| byte == &b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let event: Value = serde_json::from_slice(line).map_err(|error| {
            anyhow::anyhow!("invalid harness NDJSON frame {}: {error}", frame_index + 1)
        })?;
        let is_terminal =
            event.get("event_type").and_then(Value::as_str) == Some(admission.expected_terminal);
        admission.observe(&event)?;
        observed_events += 1;
        if is_terminal {
            terminal_event = Some(event);
        } else {
            let event_type = event
                .get("event_type")
                .and_then(Value::as_str)
                .unwrap_or("harness_event")
                .to_string();
            execution_log::append(pool, task_id, company_id, &event_type, actor, event).await?;
        }
    }
    if observed_events == 0 {
        anyhow::bail!("no harness NDJSON events in successful response");
    }
    admission.finish()?;
    Ok(terminal_event.expect("successful admission records its terminal event"))
}

#[cfg(test)]
mod elicitation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use sqlx::PgPool;
    use std::io::Write;
    use std::time::Duration;

    struct CapturedLogWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for CapturedLogWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("captured log lock poisoned")
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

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
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Harness task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    async fn seed_run(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
               VALUES(
                   $1,$2,'claude_harness','running',
                   jsonb_build_object(
                       'harness_owner_id',$3::text,
                       'harness_lease_expires_at_epoch_ms',
                       (extract(epoch FROM clock_timestamp()) * 1000)::bigint + $4::bigint,
                       'task_lifecycle_authority','none',
                       'result_classification','observational_nonterminal'
                   )
               )
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(harness_process_owner_id())
        .bind(HARNESS_LEASE_DURATION_MS)
        .fetch_one(pool)
        .await
        .expect("seed running harness run")
    }

    fn successful_harness_terminal(backend: &str) -> Value {
        let event_type = match backend {
            "claude_harness" => "background_completion",
            "ax_harness" => "ax_turn_complete",
            other => panic!("unsupported test harness backend {other}"),
        };
        json!({
            "event_type": event_type,
            "success": true,
            "harness_state": "completed"
        })
    }

    #[test]
    fn supported_registry_excludes_ungoverned_execution_lifecycles() {
        let backends = list_backends();
        assert!(backends
            .iter()
            .any(|backend| backend.id == HSM_NATIVE_WORKER_ID && backend.available));
        assert!(backends
            .iter()
            .any(|backend| backend.id == "rlm_repl" && backend.available));
        assert!(backends
            .iter()
            .any(|backend| backend.id == "remote_daemon" && !backend.available));
        assert!(!backends
            .iter()
            .any(|backend| backend.id == "claude_harness"));
        assert!(!backends.iter().any(|backend| backend.id == "ax_harness"));
    }

    /// Seed a governed principal (agent + token + SCOPE_TASKS delegation) so
    /// the controlled-execute admission revalidation is reachable in tests.
    async fn governed_task_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed delegation root");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed governed agent");
        let token = format!("hsmp_exec_{}_{}", name, Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed task delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    /// Public-seam contract for the retired remote-daemon lane: dispatching
    /// through the controlled-execute route must answer HTTP 410 AND leave a
    /// durable reason-coded `dispatch_refused` receipt — not just hide the
    /// backend from the registry.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn retired_remote_daemon_dispatch_returns_gone_with_a_durable_refusal_receipt(
        pool: PgPool,
    ) {
        let (company_id, task_id) = seed_task(&pool, "remote-daemon-retired").await;
        let headers = governed_task_headers(&pool, company_id, "operator").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-remote-daemon-retired"),
            Some(pool.clone()),
        );

        let (status, body) = post_controlled_execute(
            State(state),
            axum::extract::Path(task_id),
            headers,
            axum::Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "operator".into(),
                platform_authority: false,
            }),
            Json(ControlledExecuteBody {
                backend: Some("remote_daemon".into()),
                actor: None,
                prompt: None,
                skill_slug: None,
                ralph_iterations: None,
                risk_level: None,
            }),
        )
        .await
        .expect_err("retired remote-daemon dispatch must refuse");
        assert_eq!(status, StatusCode::GONE, "refusal body: {}", body.0);
        assert_eq!(body.0["code"], "remote_daemon_execution_retired");

        let (event_type, actor, payload): (String, String, Value) = sqlx::query_as(
            r#"SELECT event_type,actor,payload FROM task_events
                WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("retired dispatch must leave a durable refusal receipt");
        assert_eq!(event_type, "dispatch_refused");
        assert_eq!(actor, "company-os-admission");
        assert_eq!(payload["reason"], "remote_daemon_execution_retired");
        assert_eq!(payload["http_status"], 410);
    }

    async fn install_receipt_failure(pool: &PgPool, event_type: &str) {
        let trigger = match event_type {
            "execution_start" => {
                r#"CREATE FUNCTION fail_controller_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN RAISE EXCEPTION 'forced execution_start receipt failure'; END
                   $$;
                   CREATE TRIGGER fail_controller_receipt BEFORE INSERT ON task_events
                   FOR EACH ROW WHEN (NEW.event_type = 'execution_start')
                   EXECUTE FUNCTION fail_controller_receipt();"#
            }
            "tool_failure" => {
                r#"CREATE FUNCTION fail_controller_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN RAISE EXCEPTION 'forced stream receipt failure'; END
                   $$;
                   CREATE TRIGGER fail_controller_receipt BEFORE INSERT ON task_events
                   FOR EACH ROW WHEN (NEW.event_type = 'tool_failure')
                   EXECUTE FUNCTION fail_controller_receipt();"#
            }
            "execution_complete" => {
                r#"CREATE FUNCTION fail_controller_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN RAISE EXCEPTION 'forced execution_complete receipt failure'; END
                   $$;
                   CREATE TRIGGER fail_controller_receipt BEFORE INSERT ON task_events
                   FOR EACH ROW WHEN (NEW.event_type = 'execution_complete')
                   EXECUTE FUNCTION fail_controller_receipt();"#
            }
            "execution_error" => {
                r#"CREATE FUNCTION fail_controller_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN RAISE EXCEPTION 'forced execution_error receipt failure'; END
                   $$;
                   CREATE TRIGGER fail_controller_receipt BEFORE INSERT ON task_events
                   FOR EACH ROW WHEN (NEW.event_type = 'execution_error')
                   EXECUTE FUNCTION fail_controller_receipt();"#
            }
            other => panic!("unsupported failure event {other}"),
        };
        sqlx::raw_sql(trigger)
            .execute(pool)
            .await
            .expect("install controller receipt failure trigger");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_start_receipt_failure_rolls_back_run_creation(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-start-rollback").await;
        install_receipt_failure(&pool, "execution_start").await;

        let result = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await;
        let error = result.expect_err("start receipt failure must be returned");
        assert!(
            error
                .to_string()
                .contains("forced execution_start receipt failure"),
            "start must reach the receipt insert before rolling back: {error}"
        );

        let runs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE task_id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let next_event_seq: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((runs, receipts, next_event_seq), (0, 0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_stream_receipt_failure_propagates_and_stops_consumption(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-stream-failure").await;
        install_receipt_failure(&pool, "tool_failure").await;
        let ndjson = br#"{"event_type":"tool_start","tool":"rg"}
{"event_type":"tool_failure","tool":"rg"}
{"event_type":"must_not_persist"}
"#;

        let error =
            persist_harness_ndjson_bytes(ndjson, &pool, task_id, company_id, "controller-test")
                .await
                .expect_err("stream receipt failure must abort consumption");
        assert!(error.to_string().contains("forced stream receipt failure"));

        let events: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["tool_start"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_completion_receipt_failure_cannot_mark_run_success(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-complete-rollback").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        install_receipt_failure(&pool, "execution_complete").await;

        let result = complete_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            "controller-test",
            json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }),
        )
        .await;
        let error = result.expect_err("completion receipt failure must be returned");
        assert!(
            error
                .to_string()
                .contains("forced execution_complete receipt failure"),
            "completion must update the run then reach the receipt insert: {error}"
        );

        let (status, finished_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as(
                "SELECT status,finished_at FROM agent_runs WHERE id=$1 AND task_id=$2 AND company_id=$3",
            )
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
        assert!(finished_at.is_none());
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type IN ('background_completion','execution_complete')",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_error_receipt_failure_is_returned_and_preserves_non_success(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-error-rollback").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        install_receipt_failure(&pool, "execution_error").await;

        let error = fail_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            "controller-test",
            "harness stream failed",
        )
        .await
        .expect_err("error receipt failure must reach the owner");
        assert!(error
            .to_string()
            .contains("forced execution_error receipt failure"));

        let (status, finished_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as(
                "SELECT status,finished_at FROM agent_runs WHERE id=$1 AND task_id=$2 AND company_id=$3",
            )
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_ne!(status, "success");
        assert_eq!(status, "running");
        assert!(finished_at.is_none());
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='execution_error'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_ndjson_rejects_malformed_nonblank_middle_frame(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-malformed-middle").await;
        let ndjson = br#"{"event_type":"first"}
not-json
{"event_type":"must_not_persist"}
"#;

        let error =
            persist_harness_ndjson_bytes(ndjson, &pool, task_id, company_id, "controller-test")
                .await
                .expect_err("malformed middle frame must abort the response");
        assert!(error.to_string().contains("invalid harness NDJSON frame"));
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["first"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_ndjson_rejects_truncated_final_frame(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-truncated-tail").await;
        let ndjson = br#"{"event_type":"first"}
{"event_type":"truncated""#;

        let error =
            persist_harness_ndjson_bytes(ndjson, &pool, task_id, company_id, "controller-test")
                .await
                .expect_err("truncated final frame must abort the response");
        assert!(error.to_string().contains("invalid harness NDJSON frame"));
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["first"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_ndjson_rejects_entirely_malformed_body(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-entirely-malformed").await;

        let error = persist_harness_ndjson_bytes(
            b"definitely-not-json",
            &pool,
            task_id,
            company_id,
            "controller-test",
        )
        .await
        .expect_err("entirely malformed response must fail");
        assert!(error.to_string().contains("invalid harness NDJSON frame"));
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_ndjson_rejects_empty_success_body(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-empty-body").await;

        let error =
            persist_harness_ndjson_bytes(b"", &pool, task_id, company_id, "controller-test")
                .await
                .expect_err("empty 2xx response must be incomplete");
        assert!(error.to_string().contains("no harness NDJSON events"));
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_ndjson_accepts_valid_final_frame_without_newline(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-no-final-newline").await;

        persist_harness_ndjson_bytes(
            br#"{"event_type":"final_without_newline"}"#,
            &pool,
            task_id,
            company_id,
            "controller-test",
        )
        .await
        .expect("valid final frame must not require a trailing newline");
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["final_without_newline"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_invalid_or_empty_response_records_error_never_completion(pool: PgPool) {
        for (case, body) in [
            ("malformed", b"not-json".as_slice()),
            ("empty", b"".as_slice()),
        ] {
            let (company_id, task_id) = seed_task(&pool, &format!("harness-response-{case}")).await;
            let run_id = seed_run(&pool, company_id, task_id).await;

            settle_harness_response_bytes(
                body,
                &pool,
                task_id,
                company_id,
                run_id,
                "claude_harness",
                "controller-test",
            )
            .await
            .expect_err("invalid response must reach failed terminalization");

            let status: String = sqlx::query_scalar(
                "SELECT status FROM agent_runs WHERE id=$1 AND task_id=$2 AND company_id=$3",
            )
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(status, "error", "case={case}");
            let events: Vec<String> = sqlx::query_scalar(
                "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
            )
            .bind(task_id)
            .bind(company_id)
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(events, vec!["execution_error"], "case={case}");
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_success_commits_terminal_state_and_completion_receipt(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-success-ordering").await;
        let run_id = seed_run(&pool, company_id, task_id).await;

        complete_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            "controller-test",
            json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }),
        )
        .await
        .expect("successful terminal transaction must commit");

        let (status, finished_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as(
                "SELECT status,finished_at FROM agent_runs WHERE id=$1 AND task_id=$2 AND company_id=$3",
            )
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "success");
        assert!(finished_at.is_some());
        let payload: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='execution_complete'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("completion receipt commits with state");
        assert_eq!(payload.0["run_id"], json!(run_id));
        assert_eq!(payload.0["backend"], "claude_harness");
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2 ORDER BY seq",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["background_completion", "execution_complete"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_update_rejects_wrong_tenant_without_receipt(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-owner").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('harness-terminal-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let error = complete_harness_run(
            &pool,
            task_id,
            other_company_id,
            run_id,
            "claude_harness",
            "controller-test",
            json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }),
        )
        .await
        .expect_err("wrong tenant must fail the exact run guard");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_update_rejects_already_terminal_without_duplicate(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-already-terminal").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();

        let error = complete_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            "controller-test",
            json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }),
        )
        .await
        .expect_err("already-terminal run must fail the exact running guard");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "error");
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(receipts, 0);
    }

    #[test]
    fn harness_start_row_not_found_maps_to_sanitized_not_found() {
        let task_id = Uuid::new_v4();
        let (status, Json(body)) = harness_start_http_error(task_id, sqlx::Error::RowNotFound);
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "task not found");
        assert!(!body.to_string().contains("RowNotFound"));
    }

    #[test]
    fn harness_start_database_error_maps_to_sanitized_server_error() {
        let task_id = Uuid::new_v4();
        let (status, Json(body)) = harness_start_http_error(
            task_id,
            sqlx::Error::Protocol("secret database detail".to_string()),
        );
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], "failed to start harness execution");
        assert!(!body.to_string().contains("secret database detail"));
    }

    #[test]
    fn harness_start_insert_derives_owner_lease_atomically_from_database_clock() {
        let sql = HARNESS_START_INSERT_SQL
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert!(sql.contains(
            "INSERT INTO agent_runs (company_id, task_id, external_system, status, meta)"
        ));
        assert!(sql.contains("'harness_owner_id', $4::text"));
        assert!(sql.contains(
            "'harness_lease_expires_at_epoch_ms', (extract(epoch FROM clock_timestamp()) * 1000)::bigint + $5::bigint"
        ));
        assert!(sql.contains("'task_lifecycle_authority', 'none'"));
        assert!(sql.contains("'result_classification', 'observational_nonterminal'"));
        assert!(sql.contains("RETURNING id, (meta->>'harness_lease_expires_at_epoch_ms')::bigint"));
        assert!(!sql.contains("'harness_lease_expires_at_epoch_ms', $5::bigint"));
    }

    #[test]
    fn post_lock_fence_owner_lock_sql_is_exact_identity_only_without_expiry() {
        let sql = HARNESS_OWNER_LOCK_SQL
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        for predicate in [
            "id=$1",
            "task_id=$2",
            "company_id=$3",
            "status='running'",
            "external_system=$4",
            "meta->>'harness_owner_id'=$5",
            "FOR UPDATE",
        ] {
            assert!(
                sql.contains(predicate),
                "missing exact identity lock predicate: {predicate}"
            );
        }
        assert!(!sql.contains("harness_lease_expires_at_epoch_ms"));
        assert!(!sql.contains("clock_timestamp"));
        assert!(!sql.contains("extract(epoch"));
        assert!(!sql.contains("now()"));
    }

    #[test]
    fn post_lock_fence_live_lease_sql_is_exact_and_uses_database_time() {
        let sql = HARNESS_POST_LOCK_LIVE_LEASE_SQL
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        for predicate in [
            "id=$1",
            "task_id=$2",
            "company_id=$3",
            "status='running'",
            "external_system=$4",
            "meta->>'harness_owner_id'=$5",
            "jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'",
            "> floor(extract(epoch FROM clock_timestamp()) * 1000)",
        ] {
            assert!(
                sql.contains(predicate),
                "missing exact post-lock live-lease predicate: {predicate}"
            );
        }
        assert!(!sql.contains("FOR UPDATE"));
        assert!(!sql.contains("now()"));
    }

    #[test]
    fn post_lock_fence_checks_expiry_only_after_identity_lock_returns() {
        let source = include_str!("execution_controller.rs");
        let body = source
            .split("async fn fence_live_owned_harness_run_tx(")
            .nth(1)
            .expect("shared live-owner fence exists")
            .split("async fn append_owned_harness_event(")
            .next()
            .expect("shared fence has an operation boundary");
        let lock = body
            .find("lock_owned_harness_run_identity_tx(")
            .expect("shared fence acquires the identity lock");
        let live = body
            .find("ensure_owned_harness_run_lease_live_tx(")
            .expect("shared fence checks the live lease");

        assert!(
            lock < live,
            "lease expiry must be checked after lock acquisition"
        );
    }

    #[test]
    fn post_lock_fence_precedes_every_owned_operation_mutation() {
        let source = include_str!("execution_controller.rs");
        for (operation, boundary, mutation) in [
            (
                "async fn append_owned_harness_event(",
                "async fn complete_owned_harness_run(",
                "execution_log::append_tx(",
            ),
            (
                "async fn complete_owned_harness_run(",
                "enum HarnessReceiptFailure",
                "update_owned_harness_run_status_tx(",
            ),
            (
                "async fn fail_owned_harness_run(",
                "#[cfg(test)]\nasync fn complete_harness_run(",
                "update_owned_harness_run_status_tx(",
            ),
            (
                "async fn renew_harness_run_lease(",
                "#[derive(sqlx::FromRow)]",
                "renew_owned_harness_run_lease_tx(",
            ),
        ] {
            let body = source
                .split(operation)
                .nth(1)
                .unwrap_or_else(|| panic!("operation exists: {operation}"))
                .split(boundary)
                .next()
                .unwrap_or_else(|| panic!("operation boundary exists: {boundary}"));
            let fence = body
                .find("fence_live_owned_harness_run_tx(")
                .unwrap_or_else(|| panic!("operation uses shared post-lock fence: {operation}"));
            let mutation = body
                .find(mutation)
                .unwrap_or_else(|| panic!("operation mutation exists: {operation}"));
            assert!(
                fence < mutation,
                "operation must complete its post-lock fence before mutation: {operation}"
            );
        }
    }

    #[test]
    fn harness_lifecycle_uses_task_before_run_lock_order() {
        let source = include_str!("execution_controller.rs");
        let fence = source
            .split("async fn fence_live_owned_harness_run_tx(")
            .nth(1)
            .expect("shared harness fence exists")
            .split("async fn append_owned_harness_event(")
            .next()
            .expect("shared harness fence has a boundary");
        let task_lock = fence
            .find("lock_dispatch_task_before_run_tx(")
            .expect("harness fence acquires the task authority row");
        let run_lock = fence
            .find("lock_owned_harness_run_identity_tx(")
            .expect("harness fence acquires the run identity row");
        assert!(
            task_lock < run_lock,
            "harness lifecycle must acquire task authority before the run lock"
        );

        let start = source
            .split("async fn start_harness_run(")
            .nth(1)
            .expect("harness start exists")
            .split("fn harness_task_lookup_http_error(")
            .next()
            .expect("harness start has a boundary");
        assert!(
            start
                .find("lock_dispatch_task_before_run_tx(")
                .expect("start acquires task authority")
                < start
                    .find("HARNESS_START_INSERT_SQL")
                    .expect("start inserts a run"),
            "harness start must lock task authority before inserting the run"
        );

        let reaper = source
            .split("async fn fail_expired_harness_run(")
            .nth(1)
            .expect("harness reaper exists")
            .split("async fn reconcile_expired_harness_runs(")
            .next()
            .expect("harness reaper has a boundary");
        assert!(
            reaper
                .find("lock_dispatch_task_before_run_tx(")
                .expect("reaper acquires task authority")
                < reaper
                    .find("UPDATE agent_runs")
                    .expect("reaper updates the run"),
            "harness reaper must lock task authority before updating the run"
        );
    }

    #[test]
    fn harness_success_transaction_uses_two_checked_transactional_appends() {
        let source = include_str!("execution_controller.rs");
        let body = source
            .split("async fn complete_owned_harness_run(")
            .nth(1)
            .expect("success settlement function exists")
            .split("enum HarnessReceiptFailure")
            .next()
            .expect("success settlement function has a boundary");

        assert_eq!(body.matches("execution_log::append_tx(").count(), 2);
        let terminal = body.find("terminal_event_type").unwrap();
        let completion = body.find("\"execution_complete\"").unwrap();
        assert!(
            terminal < completion,
            "terminal proof must precede completion"
        );
        assert!(body.contains("tx.commit().await"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_start_records_owner_and_future_lease(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-start-lease").await;

        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect("start harness run");
        let meta: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT meta FROM agent_runs WHERE id=$1 AND task_id=$2 AND company_id=$3",
        )
        .bind(run_id)
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id = meta.0["harness_owner_id"]
            .as_str()
            .expect("owner identity must be durable");
        Uuid::parse_str(owner_id).expect("owner identity must be a UUID");
        assert_eq!(meta.0["task_lifecycle_authority"], "none");
        assert_eq!(meta.0["result_classification"], "observational_nonterminal");
        let expires_at_ms = meta.0["harness_lease_expires_at_epoch_ms"]
            .as_i64()
            .expect("lease deadline must be a durable integer");
        assert!(expires_at_ms > chrono::Utc::now().timestamp_millis());
    }

    async fn set_harness_lease(
        pool: &PgPool,
        run_id: Uuid,
        owner_id: Uuid,
        expires_at_epoch_ms: i64,
    ) {
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = meta || jsonb_build_object(
                   'harness_owner_id', $2::text,
                   'harness_lease_expires_at_epoch_ms', $3::bigint
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .bind(owner_id)
        .bind(expires_at_epoch_ms)
        .execute(pool)
        .await
        .expect("set harness lease fixture");
    }

    #[derive(Clone, Copy)]
    enum BlockedHarnessOperation {
        Append,
        Renew,
        Success,
        Error,
    }

    async fn set_short_harness_lease_from_database_clock(
        pool: &PgPool,
        run_id: Uuid,
        owner_id: Uuid,
    ) -> i64 {
        sqlx::query_scalar(
            r#"UPDATE agent_runs
               SET meta = meta || jsonb_build_object(
                   'harness_owner_id', $2::text,
                   'harness_lease_expires_at_epoch_ms',
                   floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint + 2000
               )
               WHERE id=$1
               RETURNING (meta->>'harness_lease_expires_at_epoch_ms')::bigint"#,
        )
        .bind(run_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("set short database-clock lease")
    }

    async fn wait_for_postgres_lock_wait_while_lease_is_live(
        pool: &PgPool,
        run_id: Uuid,
        application_name: &str,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    r#"SELECT EXISTS(
                           SELECT 1 FROM pg_stat_activity
                           WHERE datname=current_database()
                             AND application_name=$1
                             AND wait_event_type='Lock'
                             AND query LIKE '%agent_runs%'
                       )"#,
                )
                .bind(application_name)
                .fetch_one(pool)
                .await
                .expect("observe blocked contender");
                if waiting {
                    let live: bool = sqlx::query_scalar(
                        r#"SELECT (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                                      > floor(extract(epoch FROM clock_timestamp()) * 1000)
                           FROM agent_runs WHERE id=$1"#,
                    )
                    .bind(run_id)
                    .fetch_one(pool)
                    .await
                    .expect("read lease while contender waits");
                    assert!(live, "contender must begin waiting before lease expiry");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("contender reaches the owned-run lock before lease expiry");
    }

    async fn wait_until_harness_lease_expires(pool: &PgPool, run_id: Uuid) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let expired: bool = sqlx::query_scalar(
                    r#"SELECT (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                                      <= floor(extract(epoch FROM clock_timestamp()) * 1000)
                           FROM agent_runs WHERE id=$1"#,
                )
                .bind(run_id)
                .fetch_one(pool)
                .await
                .expect("read lease expiry");
                if expired {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("short lease expires while contender remains blocked");
    }

    async fn assert_blocked_harness_operation_rechecks_expiry_after_lock(
        pool: PgPool,
        slug: &str,
        application_name: &str,
        operation: BlockedHarnessOperation,
    ) {
        let (company_id, task_id) = seed_task(&pool, slug).await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect("start owned harness run");
        let owner_id = harness_process_owner_id();
        let initial_expiry =
            set_short_harness_lease_from_database_clock(&pool, run_id, owner_id).await;

        let mut blocker = pool.begin().await.expect("begin identity-lock blocker");
        sqlx::query(HARNESS_OWNER_LOCK_SQL)
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .bind("claude_harness")
            .bind(owner_id.to_string())
            .fetch_one(&mut *blocker)
            .await
            .expect("identity-lock unchanged owned row");

        let contender_options = pool
            .connect_options()
            .as_ref()
            .clone()
            .application_name(application_name);
        let contender_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with(contender_options)
            .await
            .expect("connect named contender pool");
        let operation_task = tokio::spawn(async move {
            match operation {
                BlockedHarnessOperation::Append => {
                    append_owned_harness_event(
                        &contender_pool,
                        task_id,
                        company_id,
                        run_id,
                        "claude_harness",
                        owner_id,
                        "controller-test",
                        json!({ "event_type": "tool_start" }),
                    )
                    .await
                }
                BlockedHarnessOperation::Renew => {
                    renew_harness_run_lease(
                        &contender_pool,
                        task_id,
                        company_id,
                        run_id,
                        "claude_harness",
                        owner_id,
                    )
                    .await
                }
                BlockedHarnessOperation::Success => {
                    complete_owned_harness_run(
                        &contender_pool,
                        task_id,
                        company_id,
                        run_id,
                        "claude_harness",
                        owner_id,
                        "controller-test",
                        successful_harness_terminal("claude_harness"),
                    )
                    .await
                }
                BlockedHarnessOperation::Error => {
                    fail_owned_harness_run(
                        &contender_pool,
                        task_id,
                        company_id,
                        run_id,
                        "claude_harness",
                        owner_id,
                        "controller-test",
                        HarnessReceiptFailure::Stable("harness_worker_failed"),
                    )
                    .await
                }
            }
        });

        wait_for_postgres_lock_wait_while_lease_is_live(&pool, run_id, application_name).await;
        assert!(
            !operation_task.is_finished(),
            "operation remains lock-blocked"
        );
        wait_until_harness_lease_expires(&pool, run_id).await;
        blocker
            .commit()
            .await
            .expect("release unchanged owned-run row");

        let error = tokio::time::timeout(Duration::from_secs(2), operation_task)
            .await
            .expect("blocked operation resolves after lock release")
            .expect("blocked operation task joins")
            .expect_err("post-lock expiry rejects the operation");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let (status, finished_at, expiry): (String, Option<chrono::DateTime<chrono::Utc>>, i64) =
            sqlx::query_as(
                r#"SELECT status,finished_at,
                      (meta->>'harness_lease_expires_at_epoch_ms')::bigint
               FROM agent_runs WHERE id=$1"#,
            )
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("read unchanged run after rejection");
        assert_eq!(status, "running");
        assert!(finished_at.is_none());
        assert_eq!(
            expiry, initial_expiry,
            "rejected renewal cannot resurrect lease"
        );
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .expect("read proofs after rejection");
        assert_eq!(events, vec!["execution_start"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_expired_orphan_is_reconciled_with_error_receipt(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-expired-orphan").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        set_harness_lease(
            &pool,
            run_id,
            Uuid::new_v4(),
            chrono::Utc::now().timestamp_millis() - 60_000,
        )
        .await;

        let reconciled = reconcile_expired_harness_runs(&pool)
            .await
            .expect("reconcile expired harness runs");
        assert_eq!(reconciled, 1);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "error");
        let payload: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='execution_error'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("expired orphan must have an error receipt");
        assert_eq!(payload.0["run_id"], json!(run_id));
        assert_eq!(payload.0["error"], HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_active_future_lease_is_not_reaped(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-active-lease").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        set_harness_lease(
            &pool,
            run_id,
            Uuid::new_v4(),
            chrono::Utc::now().timestamp_millis() + 60_000,
        )
        .await;

        let reconciled = reconcile_expired_harness_runs(&pool)
            .await
            .expect("scan active harness runs");
        assert_eq!(reconciled, 0);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_renewed_lease_is_not_reaped(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-renewed-lease").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        let owner_id = Uuid::new_v4();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() + 1_000,
        )
        .await;

        renew_harness_run_lease(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
        )
        .await
        .expect("active owner renews its exact lease");
        let reconciled = reconcile_expired_harness_runs(&pool)
            .await
            .expect("scan renewed harness runs");
        assert_eq!(reconciled, 0);
        let (status, expires_at): (String, i64) = sqlx::query_as(
            r#"SELECT status,(meta->>'harness_lease_expires_at_epoch_ms')::bigint
               FROM agent_runs WHERE id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "running");
        assert!(expires_at > chrono::Utc::now().timestamp_millis());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_reaper_rejects_stale_candidate_renewed_before_guarded_update(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-reaper-stale-candidate").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        let owner_id = Uuid::new_v4();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;
        let stale_candidate = ExpiredHarnessRun {
            id: run_id,
            task_id,
            company_id,
            backend: "claude_harness".to_string(),
            owner_id: owner_id.to_string(),
        };

        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() + 60_000,
        )
        .await;
        assert!(
            !fail_expired_harness_run(&pool, &stale_candidate)
                .await
                .expect("guarded reaper update completes"),
            "candidate renewed after the scan must not be terminalized"
        );
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("read renewed candidate status");
        assert_eq!(status, "running");
        let error_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_error'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count stale-candidate error receipts");
        assert_eq!(error_receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_renewal_rejects_wrong_owner(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-wrong-owner").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        let owner_id = Uuid::new_v4();
        let expires_at = chrono::Utc::now().timestamp_millis() + 60_000;
        set_harness_lease(&pool, run_id, owner_id, expires_at).await;

        let error = renew_harness_run_lease(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            Uuid::new_v4(),
        )
        .await
        .expect_err("another process cannot renew this owner's lease");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let stored_expiry: i64 = sqlx::query_scalar(
            "SELECT (meta->>'harness_lease_expires_at_epoch_ms')::bigint FROM agent_runs WHERE id=$1",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored_expiry, expires_at);
    }

    fn owned_context(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
    ) -> HarnessRunContext {
        HarnessRunContext {
            pool: pool.clone(),
            task_id,
            company_id,
            run_id,
            backend: "claude_harness".to_string(),
            actor: "controller-test".to_string(),
            owner_id: harness_process_owner_id(),
        }
    }

    async fn wait_for_run_status(pool: &PgPool, run_id: Uuid, expected: &str) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let status: String =
                    sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
                        .bind(run_id)
                        .fetch_one(pool)
                        .await
                        .unwrap();
                if status == expected {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("run status must converge");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_start_is_idempotent_and_reaps_expired_orphan(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-startup-reap").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        set_harness_lease(
            &pool,
            run_id,
            Uuid::new_v4(),
            chrono::Utc::now().timestamp_millis() - 60_000,
        )
        .await;
        let slot = HarnessRunOwnerSlot::default();

        let first = slot.start(pool.clone());
        let second = slot.start(pool.clone());
        assert!(first.same_instance(&second));
        assert_eq!(slot.started_supervisor_count(), 1);
        first.wait_ready().await;

        wait_for_run_status(&pool, run_id, "error").await;
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='execution_error'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);
        first.shutdown().await.expect("shutdown test owner");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_heartbeats_registered_run_before_reaping(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-heartbeat").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let slot = HarnessRunOwnerSlot::default();
        let owner = slot.start_with_period(pool.clone(), Duration::from_millis(25));
        owner.wait_ready().await;
        let registration = register_owned_harness_run(
            &owner,
            owned_context(&pool, company_id, task_id, run_id),
            Box::pin(std::future::pending()),
        )
        .await
        .expect("register owned pending worker");
        set_harness_lease(
            &pool,
            run_id,
            harness_process_owner_id(),
            chrono::Utc::now().timestamp_millis() + 500,
        )
        .await;
        tokio::time::sleep(Duration::from_millis(750)).await;

        let reconciled = reconcile_expired_harness_runs(&pool).await.unwrap();
        assert_eq!(reconciled, 0);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
        registration.abort_handle.abort();
        registration.reaped.await.expect("aborted worker reaped");
        owner.shutdown().await.expect("shutdown test owner");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_aborts_matching_child_after_definitive_renewal_loss(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-renewal-loss").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let slot = HarnessRunOwnerSlot::default();
        let owner = slot.start_with_period(pool.clone(), Duration::from_millis(10));
        owner.wait_ready().await;
        let registration = register_owned_harness_run(
            &owner,
            owned_context(&pool, company_id, task_id, run_id),
            Box::pin(std::future::pending()),
        )
        .await
        .expect("register owned pending worker");
        sqlx::query(
            "UPDATE agent_runs SET status='error',finished_at=clock_timestamp() WHERE id=$1",
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(1), registration.reaped)
            .await
            .expect("definitive RowNotFound renewal must abort and reap the child")
            .expect("owner sends reaped acknowledgement");
        let (status, error_receipts): (String, i64) = sqlx::query_as(
            r#"SELECT r.status,
                      (SELECT count(*) FROM task_events e
                       WHERE e.task_id=r.task_id AND e.event_type='execution_error')
               FROM agent_runs r WHERE r.id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "error");
        assert_eq!(
            error_receipts, 0,
            "abort reconciliation cannot overwrite terminal state"
        );
        owner.shutdown().await.expect("shutdown test owner");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_reconciles_panic_after_worker_handle_is_dropped(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-panic").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let slot = HarnessRunOwnerSlot::default();
        let owner = slot.start(pool.clone());
        owner.wait_ready().await;
        let registration = register_owned_harness_run(
            &owner,
            owned_context(&pool, company_id, task_id, run_id),
            Box::pin(async { panic!("forced owned harness panic") }),
        )
        .await
        .expect("register panicking worker");
        drop(registration.abort_handle);
        registration.reaped.await.expect("panicked worker reaped");

        wait_for_run_status(&pool, run_id, "error").await;
        let error: String = sqlx::query_scalar(
            "SELECT payload->>'error' FROM task_events WHERE task_id=$1 AND event_type='execution_error' ORDER BY seq DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(error.contains("panicked"));
        owner.shutdown().await.expect("shutdown test owner");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_reconciles_explicit_abort(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-abort").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let slot = HarnessRunOwnerSlot::default();
        let owner = slot.start(pool.clone());
        owner.wait_ready().await;
        let registration = register_owned_harness_run(
            &owner,
            owned_context(&pool, company_id, task_id, run_id),
            Box::pin(std::future::pending()),
        )
        .await
        .expect("register pending worker");
        registration.abort_handle.abort();
        registration.reaped.await.expect("aborted worker reaped");

        wait_for_run_status(&pool, run_id, "error").await;
        let error: String = sqlx::query_scalar(
            "SELECT payload->>'error' FROM task_events WHERE task_id=$1 AND event_type='execution_error' ORDER BY seq DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(error.contains("cancelled"));
        owner.shutdown().await.expect("shutdown test owner");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_owner_registration_failure_marks_run_error(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-owner-register-fail").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let slot = HarnessRunOwnerSlot::default();
        let owner = slot.start(pool.clone());
        owner.wait_ready().await;
        owner.shutdown().await.expect("close test owner receiver");

        let error = register_owned_harness_run(
            &owner,
            owned_context(&pool, company_id, task_id, run_id),
            Box::pin(std::future::pending()),
        )
        .await
        .expect_err("closed owner must reject registration");
        assert!(error.to_string().contains("registration failed"));
        wait_for_run_status(&pool, run_id, "error").await;
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_error'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_initial_task_lookup_db_error_is_sanitized_and_logged(pool: PgPool) {
        sqlx::query("ALTER TABLE tasks RENAME TO forced_lookup_failure_tasks")
            .execute(&pool)
            .await
            .expect("force the real task lookup to fail");
        let task_id = Uuid::new_v4();
        let db_error = sqlx::query_as::<_, (Uuid, String, Option<String>)>(
            "SELECT company_id,title,specification FROM tasks WHERE id=$1",
        )
        .bind(task_id)
        .fetch_optional(&pool)
        .await
        .expect_err("renamed table must force a database lookup error");

        let captured = Arc::new(Mutex::new(Vec::new()));
        let writer_buffer = Arc::clone(&captured);
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || CapturedLogWriter(Arc::clone(&writer_buffer)))
            .finish();
        let (status, Json(body)) = tracing::subscriber::with_default(subscriber, || {
            harness_task_lookup_http_error(task_id, db_error)
        });

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], "failed to load harness task");
        let public_body = body.to_string();
        assert!(!public_body.contains("relation"));
        assert!(!public_body.contains("tasks"));
        let logs = String::from_utf8(captured.lock().expect("captured log lock poisoned").clone())
            .expect("structured logs are UTF-8");
        assert!(logs.contains(&task_id.to_string()));
        assert!(logs.contains("initial harness task lookup failed"));
        assert!(logs.contains("relation"));
        assert!(logs.contains("tasks"));
    }

    #[test]
    fn harness_terminal_admission_rejects_nonterminal_eof() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        admission
            .observe(&json!({ "event_type": "tool_start", "success": true }))
            .unwrap();
        let error = admission
            .finish()
            .expect_err("nonterminal EOF must be incomplete");
        assert!(error.to_string().contains("missing successful terminal"));
    }

    #[test]
    fn harness_terminal_admission_accepts_run_success() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        admission
            .observe(&json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }))
            .unwrap();
        admission.finish().expect("/run terminal is valid");
    }

    #[test]
    fn harness_frames_cannot_impersonate_host_prompt_delivery() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        let error = admission
            .observe(&json!({"event_type":"coding_worker_prompt_supplied"}))
            .unwrap_err();
        assert!(error.to_string().contains("host_only_execution_event"));
    }

    #[test]
    fn harness_terminal_admission_accepts_ax_success() {
        let mut admission = HarnessTerminalAdmission::new("ax_harness").unwrap();
        admission
            .observe(&json!({
                "event_type": "ax_turn_complete",
                "success": true,
                "harness_state": "completed"
            }))
            .unwrap();
        admission.finish().expect("/run-ax terminal is valid");
    }

    #[test]
    fn harness_terminal_admission_rejects_failed_terminal() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        let error = admission
            .observe(&json!({
                "event_type": "background_completion",
                "success": false,
                "harness_state": "failed"
            }))
            .expect_err("failed terminal must fail the harness run");
        assert!(error.to_string().contains("reported failure"));
    }

    #[test]
    fn harness_terminal_admission_rejects_wrong_endpoint_terminal() {
        let mut admission = HarnessTerminalAdmission::new("ax_harness").unwrap();
        let error = admission
            .observe(&json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }))
            .expect_err("/run terminal cannot complete /run-ax");
        assert!(error.to_string().contains("unexpected terminal event"));
    }

    #[test]
    fn harness_terminal_admission_rejects_duplicate_terminal() {
        let terminal = json!({
            "event_type": "background_completion",
            "success": true,
            "harness_state": "completed"
        });
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        admission.observe(&terminal).unwrap();
        let error = admission
            .observe(&terminal)
            .expect_err("duplicate terminal must be rejected");
        assert!(error.to_string().contains("frame after terminal"));
    }

    #[test]
    fn harness_terminal_admission_rejects_conflicting_terminal() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        admission
            .observe(&json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }))
            .unwrap();
        let error = admission
            .observe(&json!({
                "event_type": "ax_turn_complete",
                "success": true,
                "harness_state": "completed"
            }))
            .expect_err("conflicting terminal must be rejected");
        assert!(error.to_string().contains("frame after terminal"));
    }

    #[test]
    fn harness_terminal_admission_rejects_post_terminal_data() {
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        admission
            .observe(&json!({
                "event_type": "background_completion",
                "success": true,
                "harness_state": "completed"
            }))
            .unwrap();
        let error = admission
            .observe(&json!({ "event_type": "tool_start", "success": true }))
            .expect_err("post-terminal data must be rejected");
        assert!(error.to_string().contains("frame after terminal"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_persistence_rejects_lone_tool_start(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-lone-tool").await;
        let error = persist_harness_ndjson_bytes_for_backend(
            br#"{"event_type":"tool_start","success":true}"#,
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect_err("lone nonterminal event cannot complete /run");
        assert!(error.to_string().contains("missing successful terminal"));
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(events, vec!["tool_start"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_persistence_accepts_run_terminal_without_newline(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-run-ok").await;
        persist_harness_ndjson_bytes_for_backend(
            br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}"#,
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect("valid /run terminal without newline completes");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_persistence_accepts_ax_terminal(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-ax-ok").await;
        persist_harness_ndjson_bytes_for_backend(
            br#"{"event_type":"ax_turn_start","success":true,"harness_state":"running"}
{"event_type":"ax_turn_complete","success":true,"harness_state":"completed"}
"#,
            &pool,
            task_id,
            company_id,
            "ax_harness",
            "controller-test",
        )
        .await
        .expect("valid /run-ax terminal completes");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_persistence_rejects_failed_terminal_without_persisting_it(
        pool: PgPool,
    ) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-failed").await;
        let error = persist_harness_ndjson_bytes_for_backend(
            br#"{"event_type":"background_completion","success":false,"harness_state":"failed"}"#,
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect_err("failed /run terminal must fail");
        assert!(error.to_string().contains("reported failure"));
        let stored: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='background_completion'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_terminal_persistence_rejects_post_terminal_frame(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-post-data").await;
        let error = persist_harness_ndjson_bytes_for_backend(
            br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}
{"event_type":"tool_start","success":true}
"#,
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .expect_err("nonblank post-terminal data must fail");
        assert!(error.to_string().contains("frame after terminal"));
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(events.is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_live_event_is_rejected_after_lease_expiry_without_a_late_row(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-live-event-expired").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;

        let error = append_owned_harness_event(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
            "controller-test",
            json!({ "event_type": "tool_start" }),
        )
        .await
        .expect_err("expired owner cannot append live proof");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let late_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='tool_start'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(late_rows, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_live_event_is_rejected_after_reap_without_a_late_row(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-live-event-reaped").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;
        assert_eq!(reconcile_expired_harness_runs(&pool).await.unwrap(), 1);

        let error = append_owned_harness_event(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
            "controller-test",
            json!({ "event_type": "tool_start" }),
        )
        .await
        .expect_err("reaped owner cannot append live proof");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(events, vec!["execution_start", "execution_error"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_live_append_rechecks_expiry_after_waiting_on_identity_lock(pool: PgPool) {
        assert_blocked_harness_operation_rechecks_expiry_after_lock(
            pool,
            "harness-post-lock-append",
            "hsm-post-lock-append",
            BlockedHarnessOperation::Append,
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_renewal_rechecks_expiry_after_waiting_on_identity_lock(pool: PgPool) {
        assert_blocked_harness_operation_rechecks_expiry_after_lock(
            pool,
            "harness-post-lock-renew",
            "hsm-post-lock-renew",
            BlockedHarnessOperation::Renew,
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_success_rechecks_expiry_after_waiting_on_identity_lock(pool: PgPool) {
        assert_blocked_harness_operation_rechecks_expiry_after_lock(
            pool,
            "harness-post-lock-success",
            "hsm-post-lock-success",
            BlockedHarnessOperation::Success,
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_error_rechecks_expiry_after_waiting_on_identity_lock(pool: PgPool) {
        assert_blocked_harness_operation_rechecks_expiry_after_lock(
            pool,
            "harness-post-lock-error",
            "hsm-post-lock-error",
            BlockedHarnessOperation::Error,
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_expiry_after_terminal_eof_rejects_success_and_terminal_proof(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-terminal-expiry-gap").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let stream = futures_util::stream::iter(vec![Ok::<_, &'static str>(Bytes::from_static(
            br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}"#,
        ))]);
        let terminal =
            consume_bounded_harness_stream(stream, "claude_harness", tiny_stream_limits(), |_| {
                std::future::ready(Ok(()))
            })
            .await
            .expect("terminal is admitted but remains deferred");
        set_harness_lease(
            &pool,
            run_id,
            harness_process_owner_id(),
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;

        settle_harness_stream_result(
            Ok(terminal),
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            harness_process_owner_id(),
            "controller-test",
        )
        .await
        .expect_err("expiry between EOF and settlement must reject success");
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
        let success_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type IN ('background_completion','execution_complete')",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(success_rows, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_fence_rejects_stale_owner_success_after_expiry(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-fence-stale-success").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;

        let error = complete_owned_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
            "controller-test",
            successful_harness_terminal("claude_harness"),
        )
        .await
        .expect_err("expired owner cannot terminalize success");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_fence_rejects_stale_renewal(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-fence-stale-renew").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;

        let error = renew_harness_run_lease(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
        )
        .await
        .expect_err("expired owner cannot resurrect its lease");
        assert!(matches!(error, sqlx::Error::RowNotFound));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_fence_active_renewal_beats_concurrent_reaper(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-fence-renew-race").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let second_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("connect independent contender pool");
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let renew_barrier = Arc::clone(&barrier);
        let renew_pool = pool.clone();
        let renew = tokio::spawn(async move {
            renew_barrier.wait().await;
            renew_harness_run_lease(
                &renew_pool,
                task_id,
                company_id,
                run_id,
                "claude_harness",
                harness_process_owner_id(),
            )
            .await
        });
        let reap_barrier = Arc::clone(&barrier);
        let reap = tokio::spawn(async move {
            reap_barrier.wait().await;
            reconcile_expired_harness_runs(&second_pool).await
        });

        renew
            .await
            .expect("renew task joins")
            .expect("active renewal succeeds");
        assert_eq!(reap.await.expect("reaper task joins").unwrap(), 0);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_fence_reaper_then_rejects_old_terminal(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-fence-reaper-wins").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();
        set_harness_lease(
            &pool,
            run_id,
            owner_id,
            chrono::Utc::now().timestamp_millis() - 1,
        )
        .await;
        assert_eq!(reconcile_expired_harness_runs(&pool).await.unwrap(), 1);

        let error = complete_owned_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            owner_id,
            "controller-test",
            successful_harness_terminal("claude_harness"),
        )
        .await
        .expect_err("reaped run rejects the old owner's terminal");
        assert!(matches!(error, sqlx::Error::RowNotFound));
        let completion_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_complete'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(completion_receipts, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_lease_fence_rejects_wrong_backend_and_owner(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-fence-wrong-identity").await;
        let run_id = start_harness_run(
            &pool,
            task_id,
            company_id,
            "claude_harness",
            "controller-test",
        )
        .await
        .unwrap();
        let owner_id = harness_process_owner_id();

        let wrong_backend = complete_owned_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "ax_harness",
            owner_id,
            "controller-test",
            successful_harness_terminal("ax_harness"),
        )
        .await
        .expect_err("wrong backend cannot terminalize");
        assert!(matches!(wrong_backend, sqlx::Error::RowNotFound));
        let wrong_owner = complete_owned_harness_run(
            &pool,
            task_id,
            company_id,
            run_id,
            "claude_harness",
            Uuid::new_v4(),
            "controller-test",
            successful_harness_terminal("claude_harness"),
        )
        .await
        .expect_err("wrong owner cannot terminalize");
        assert!(matches!(wrong_owner, sqlx::Error::RowNotFound));
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
    }

    fn tiny_stream_limits() -> HarnessStreamLimits {
        HarnessStreamLimits {
            max_frame_bytes: 128,
            max_total_bytes: 512,
            idle_timeout: Duration::from_millis(50),
            absolute_timeout: Duration::from_millis(200),
        }
    }

    #[test]
    fn harness_stream_limits_use_bounded_defaults() {
        let limits = HarnessStreamLimits::from_lookup(|_| None).unwrap();
        assert_eq!(limits.max_frame_bytes, 1024 * 1024);
        assert_eq!(limits.max_total_bytes, 64 * 1024 * 1024);
        assert_eq!(limits.idle_timeout, Duration::from_secs(60));
        assert_eq!(limits.absolute_timeout, Duration::from_secs(60 * 60));
    }

    #[test]
    fn harness_stream_limits_accept_valid_configuration() {
        let configured = HashMap::from([
            ("HSM_HARNESS_STREAM_MAX_FRAME_BYTES", "256"),
            ("HSM_HARNESS_STREAM_MAX_TOTAL_BYTES", "1024"),
            ("HSM_HARNESS_STREAM_IDLE_TIMEOUT_MS", "75"),
            ("HSM_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS", "300"),
        ]);
        let limits = HarnessStreamLimits::from_lookup(|key| {
            configured.get(key).map(|value| (*value).to_string())
        })
        .unwrap();
        assert_eq!(limits.max_frame_bytes, 256);
        assert_eq!(limits.max_total_bytes, 1024);
        assert_eq!(limits.idle_timeout, Duration::from_millis(75));
        assert_eq!(limits.absolute_timeout, Duration::from_millis(300));
    }

    #[test]
    fn harness_stream_limits_reject_zero() {
        let error = HarnessStreamLimits::from_lookup(|key| {
            (key == "HSM_HARNESS_STREAM_MAX_FRAME_BYTES").then(|| "0".to_string())
        })
        .expect_err("zero must not disable a stream bound");
        assert!(error.to_string().contains("must be greater than zero"));
    }

    #[test]
    fn harness_stream_limits_reject_total_below_frame() {
        let configured = HashMap::from([
            ("HSM_HARNESS_STREAM_MAX_FRAME_BYTES", "128"),
            ("HSM_HARNESS_STREAM_MAX_TOTAL_BYTES", "64"),
        ]);
        let error = HarnessStreamLimits::from_lookup(|key| {
            configured.get(key).map(|value| (*value).to_string())
        })
        .expect_err("total response bound cannot be smaller than one frame");
        assert!(error.to_string().contains("must be at least"));
    }

    #[test]
    fn harness_stream_limits_reject_values_above_hard_maxima() {
        let cases = [
            ("HSM_HARNESS_STREAM_MAX_FRAME_BYTES", 16 * 1024 * 1024),
            ("HSM_HARNESS_STREAM_MAX_TOTAL_BYTES", 512 * 1024 * 1024),
            ("HSM_HARNESS_STREAM_IDLE_TIMEOUT_MS", 10 * 60 * 1000),
            (
                "HSM_HARNESS_STREAM_ABSOLUTE_TIMEOUT_MS",
                24 * 60 * 60 * 1000,
            ),
        ];

        for (key, maximum) in cases {
            for invalid in [maximum + 1, u64::MAX] {
                let error = HarnessStreamLimits::from_lookup(|candidate| {
                    (candidate == key).then(|| invalid.to_string())
                })
                .expect_err("oversized stream limits must fail before runtime construction");
                assert!(
                    error.to_string().contains("must not exceed"),
                    "{key}={invalid} returned the wrong error: {error}"
                );
            }
        }
    }

    #[test]
    fn harness_stream_parser_rejects_oversized_frame() {
        let mut limits = tiny_stream_limits();
        limits.max_frame_bytes = 4;
        let mut framer = HarnessNdjsonFramer::new(limits);
        let error = framer
            .push_chunk(b"12345")
            .expect_err("partial frame must remain bounded");
        assert!(error.to_string().contains("frame exceeds"));
    }

    #[test]
    fn harness_stream_parser_rejects_oversized_total_body() {
        let mut limits = tiny_stream_limits();
        limits.max_total_bytes = 8;
        let mut framer = HarnessNdjsonFramer::new(limits);
        framer.push_chunk(b"{}\n").unwrap();
        let error = framer
            .push_chunk(b"123456")
            .expect_err("cumulative body must remain bounded");
        assert!(error.to_string().contains("body exceeds"));
    }

    #[test]
    fn harness_stream_parser_accepts_split_utf8_and_json_chunks() {
        let mut framer = HarnessNdjsonFramer::new(tiny_stream_limits());
        let frame = "{\"event_type\":\"tool_message\",\"message\":\"héllo\"}\n".as_bytes();
        let split = frame.iter().position(|byte| *byte == 0xc3).unwrap() + 1;
        assert!(framer.push_chunk(&frame[..split]).unwrap().is_empty());
        let events = framer.push_chunk(&frame[split..]).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["message"], "héllo");
        assert!(framer.finish().unwrap().is_empty());
    }

    #[test]
    fn harness_stream_parser_accepts_final_json_without_newline() {
        let mut framer = HarnessNdjsonFramer::new(tiny_stream_limits());
        framer
            .push_chunk(br#"{"event_type":"background_completion","success":true"#)
            .unwrap();
        framer
            .push_chunk(br#", "harness_state":"completed"}"#)
            .unwrap();
        let events = framer.finish().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event_type"], "background_completion");
    }

    #[test]
    fn harness_stream_parser_rejects_post_terminal_chunk() {
        let mut framer = HarnessNdjsonFramer::new(tiny_stream_limits());
        let mut admission = HarnessTerminalAdmission::new("claude_harness").unwrap();
        let terminal = framer
            .push_chunk(
                br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}
"#,
            )
            .unwrap();
        admission.observe(&terminal[0]).unwrap();
        let post = framer
            .push_chunk(
                br#"{"event_type":"tool_start","success":true}
"#,
            )
            .unwrap();
        let error = admission
            .observe(&post[0])
            .expect_err("post-terminal chunk must fail admission");
        assert!(error.to_string().contains("frame after terminal"));
    }

    #[test]
    fn harness_stream_deadline_detects_idle_and_absolute_boundaries() {
        let start = std::time::Instant::now();
        let mut deadlines = HarnessStreamDeadlines::new(
            start,
            Duration::from_millis(50),
            Duration::from_millis(200),
        );
        assert_eq!(
            deadlines
                .remaining(start + Duration::from_millis(49))
                .unwrap(),
            Duration::from_millis(1)
        );
        let idle = deadlines
            .remaining(start + Duration::from_millis(50))
            .expect_err("never-ending idle read must time out at boundary");
        assert!(idle.to_string().contains("idle timeout"));

        deadlines.note_progress(start + Duration::from_millis(40));
        assert!(deadlines
            .remaining(start + Duration::from_millis(89))
            .is_ok());
        deadlines.note_progress(start + Duration::from_millis(190));
        let absolute = deadlines
            .remaining(start + Duration::from_millis(200))
            .expect_err("continuous chunks cannot exceed absolute deadline");
        assert!(absolute.to_string().contains("absolute timeout"));
    }

    #[tokio::test]
    async fn harness_stream_driver_persists_split_frames_and_final_terminal_without_newline() {
        let stream = futures_util::stream::iter(vec![
            Ok::<_, &'static str>(Bytes::from_static(
                br#"{"event_type":"tool_start"}
{"event_type":"background_"#,
            )),
            Ok(Bytes::from_static(
                br#"completion","success":true,"harness_state":"completed"}"#,
            )),
        ]);
        let persisted = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&persisted);

        let terminal = consume_bounded_harness_stream(
            stream,
            "claude_harness",
            tiny_stream_limits(),
            move |event| {
                captured.lock().unwrap().push(event);
                std::future::ready(Ok(()))
            },
        )
        .await
        .expect("split frames and a final terminal without newline must complete");

        let event_types = persisted
            .lock()
            .unwrap()
            .iter()
            .map(|event| event["event_type"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(event_types, vec!["tool_start"]);
        assert_eq!(terminal["event_type"], "background_completion");
        assert_eq!(terminal["success"], true);
    }

    #[tokio::test]
    async fn harness_definitive_renewal_loss_aborts_only_the_matching_child() {
        let matching = tokio::spawn(std::future::pending::<()>());
        let unrelated = tokio::spawn(std::future::pending::<()>());

        let lost = apply_harness_lease_renewal_result(
            &matching.abort_handle(),
            Err(sqlx::Error::RowNotFound),
        )
        .expect("definitive lease loss is handled");

        assert!(lost);
        assert!(matching.await.unwrap_err().is_cancelled());
        assert!(!unrelated.is_finished());
        unrelated.abort();
        assert!(unrelated.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn harness_transient_renewal_error_does_not_abort_child() {
        let child = tokio::spawn(std::future::pending::<()>());

        let error = apply_harness_lease_renewal_result(
            &child.abort_handle(),
            Err(sqlx::Error::PoolTimedOut),
        )
        .expect_err("transient database errors stay visible for retry/logging");

        assert!(matches!(error, sqlx::Error::PoolTimedOut));
        assert!(!child.is_finished());
        child.abort();
        assert!(child.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn harness_stream_driver_rejects_post_terminal_before_persisting_it() {
        let stream = futures_util::stream::iter(vec![Ok::<_, &'static str>(Bytes::from_static(
            br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}
{"event_type":"tool_start"}
"#,
        ))]);
        let persisted = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&persisted);

        let error = consume_bounded_harness_stream(
            stream,
            "claude_harness",
            tiny_stream_limits(),
            move |event| {
                captured.lock().unwrap().push(event);
                std::future::ready(Ok(()))
            },
        )
        .await
        .expect_err("post-terminal frames must fail before proof persistence");

        assert!(error.to_string().contains("frame after terminal"));
        let persisted = persisted.lock().unwrap();
        assert!(persisted.is_empty());
    }

    #[tokio::test]
    async fn harness_stream_driver_persists_valid_frame_before_later_malformed_frame() {
        let stream = futures_util::stream::iter(vec![Ok::<_, &'static str>(Bytes::from_static(
            br#"{"event_type":"tool_start"}
not-json
"#,
        ))]);
        let persisted = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&persisted);

        let error = consume_bounded_harness_stream(
            stream,
            "claude_harness",
            tiny_stream_limits(),
            move |event| {
                captured.lock().unwrap().push(event);
                std::future::ready(Ok(()))
            },
        )
        .await
        .expect_err("a malformed later frame must abort after prior proof persistence");

        assert!(error.to_string().contains("invalid harness NDJSON frame 2"));
        let persisted = persisted.lock().unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0]["event_type"], "tool_start");
    }

    #[tokio::test]
    async fn harness_stream_driver_maps_transport_errors() {
        let stream = futures_util::stream::iter(vec![Err::<Bytes, _>("transport lost")]);

        let error =
            consume_bounded_harness_stream(stream, "claude_harness", tiny_stream_limits(), |_| {
                std::future::ready(Ok(()))
            })
            .await
            .expect_err("a chunk transport error must abort the response");

        assert!(error
            .to_string()
            .contains("harness response stream failed: transport lost"));
    }

    #[tokio::test]
    async fn harness_stream_driver_times_out_an_idle_body() {
        let mut limits = tiny_stream_limits();
        limits.idle_timeout = Duration::from_millis(5);
        limits.absolute_timeout = Duration::from_millis(50);
        let stream = futures_util::stream::pending::<Result<Bytes, &'static str>>();

        let error = consume_bounded_harness_stream(stream, "claude_harness", limits, |_| {
            std::future::ready(Ok(()))
        })
        .await
        .expect_err("a body that never yields must hit the idle deadline");

        assert!(error.to_string().contains("idle timeout"));
    }

    #[tokio::test]
    async fn harness_request_deadline_bounds_stalled_response_headers() {
        let deadlines = HarnessStreamDeadlines::new(
            Instant::now(),
            Duration::from_millis(50),
            Duration::from_millis(5),
        );

        let error =
            await_harness_absolute(&deadlines, "response headers", std::future::pending::<()>())
                .await
                .expect_err("header acquisition must share the request-start absolute deadline");

        assert!(error.to_string().contains("absolute timeout"));
        assert!(error.to_string().contains("response headers"));
    }

    #[tokio::test]
    async fn harness_stream_driver_counts_absolute_time_before_body_acquisition() {
        let mut limits = tiny_stream_limits();
        limits.idle_timeout = Duration::from_millis(50);
        limits.absolute_timeout = Duration::from_millis(5);
        let request_started_at = Instant::now() - Duration::from_millis(5);
        let stream = futures_util::stream::iter(vec![Ok::<_, &'static str>(Bytes::from_static(
            br#"{"event_type":"background_completion","success":true,"harness_state":"completed"}
"#,
        ))]);

        let error = consume_bounded_harness_stream_from(
            stream,
            "claude_harness",
            limits,
            request_started_at,
            |_| std::future::ready(Ok(())),
        )
        .await
        .expect_err("time spent acquiring headers must consume the absolute budget");

        assert!(error.to_string().contains("absolute timeout"));
    }

    #[tokio::test]
    async fn harness_stream_driver_continuous_chunks_cannot_cross_absolute_deadline() {
        let mut limits = tiny_stream_limits();
        limits.idle_timeout = Duration::from_millis(50);
        limits.absolute_timeout = Duration::from_millis(8);
        let stream = futures_util::stream::unfold((), |_| async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            Some((Ok::<_, &'static str>(Bytes::from_static(b"x")), ()))
        });

        let error = consume_bounded_harness_stream(stream, "claude_harness", limits, |_| {
            std::future::ready(Ok(()))
        })
        .await
        .expect_err("continuous transport progress cannot reset the absolute deadline");

        assert!(error.to_string().contains("absolute timeout"));
    }

    #[tokio::test]
    async fn harness_stream_driver_whitespace_only_chunks_do_not_extend_idle_deadline() {
        let mut limits = tiny_stream_limits();
        limits.idle_timeout = Duration::from_millis(5);
        limits.absolute_timeout = Duration::from_millis(50);
        let stream = futures_util::stream::unfold((), |_| async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            Some((Ok::<_, &'static str>(Bytes::from_static(b" \t")), ()))
        });

        let error = consume_bounded_harness_stream(stream, "claude_harness", limits, |_| {
            std::future::ready(Ok(()))
        })
        .await
        .expect_err("whitespace-only chunks are not meaningful idle progress");

        assert!(error.to_string().contains("idle timeout"));
    }

    #[tokio::test]
    async fn harness_stream_driver_bounds_stalled_proof_persistence_by_absolute_deadline() {
        let mut limits = tiny_stream_limits();
        limits.idle_timeout = Duration::from_millis(50);
        limits.absolute_timeout = Duration::from_millis(5);
        let stream = futures_util::stream::iter(vec![Ok::<_, &'static str>(Bytes::from_static(
            br#"{"event_type":"tool_start"}
{"event_type":"background_completion","success":true,"harness_state":"completed"}
"#,
        ))]);

        let error = consume_bounded_harness_stream(stream, "claude_harness", limits, |_| {
            std::future::pending::<anyhow::Result<()>>()
        })
        .await
        .expect_err("proof persistence must not outlive the request-start absolute deadline");

        assert!(error.to_string().contains("absolute timeout"));
        assert!(error.to_string().contains("proof persistence"));
    }

    #[test]
    fn harness_url_rejects_userinfo_query_fragment_and_unsupported_schemes() {
        for raw in [
            "http://user@example.test",
            "https://user:password@example.test",
            "https://example.test?api_key=secret",
            "https://example.test/#token=secret",
            "file:///tmp/harness.sock",
            "ftp://example.test/harness",
            "https:///missing-host",
        ] {
            assert!(
                parse_harness_base_url(raw).is_err(),
                "unsafe harness URL must fail closed: {raw}"
            );
        }
    }

    #[test]
    fn harness_url_join_preserves_trailing_slash_base_path_and_sanitizes_endpoint() {
        let base = parse_harness_base_url("http://127.0.0.1:8090/nested/base/").unwrap();
        let run = harness_endpoint_url(&base, "claude_harness").unwrap();
        let run_ax = harness_endpoint_url(&base, "ax_harness").unwrap();

        assert_eq!(run.as_str(), "http://127.0.0.1:8090/nested/base/run");
        assert_eq!(run_ax.as_str(), "http://127.0.0.1:8090/nested/base/run-ax");
        for endpoint in [run, run_ax] {
            assert!(endpoint.username().is_empty());
            assert!(endpoint.password().is_none());
            assert!(endpoint.query().is_none());
            assert!(endpoint.fragment().is_none());
        }
    }

    #[test]
    fn harness_url_join_preserves_configured_base_path() {
        let base = parse_harness_base_url("https://host.test/gateway/harness").unwrap();
        let run = harness_endpoint_url(&base, "claude_harness").unwrap();
        let run_ax = harness_endpoint_url(&base, "ax_harness").unwrap();

        assert_eq!(run.as_str(), "https://host.test/gateway/harness/run");
        assert_eq!(run_ax.as_str(), "https://host.test/gateway/harness/run-ax");
        for endpoint in [run, run_ax] {
            assert!(endpoint.username().is_empty());
            assert!(endpoint.password().is_none());
            assert!(endpoint.query().is_none());
            assert!(endpoint.fragment().is_none());
        }
    }

    #[test]
    fn harness_failure_projection_never_exposes_reqwest_url_or_secret_text() {
        let raw =
            "error sending request for url (https://user:secret@example.test/run?api_key=hidden)";
        let failure = HarnessRunFailure::transport(anyhow::anyhow!(raw));
        let run_id = Uuid::new_v4();
        let payload = harness_execution_error_payload(&failure, "claude_harness", run_id);
        let public = failure.public_message();

        assert_eq!(payload["error"], "harness_transport_failure");
        assert_eq!(public, "harness_transport_failure");
        assert!(!payload.to_string().contains("secret"));
        assert!(!payload.to_string().contains("api_key"));
        assert!(!public.contains("example.test"));
    }

    #[test]
    fn harness_expired_owner_receipt_uses_stable_typed_error_code() {
        let run = ExpiredHarnessRun {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            backend: "claude_harness".to_string(),
            owner_id: "https://should-not-appear.test/dynamic-owner".to_string(),
        };

        let payload = expired_harness_run_error_payload(&run);

        assert_eq!(
            payload,
            json!({
                "error": "harness_owner_lease_expired",
                "backend": "claude_harness",
                "run_id": run.id,
            })
        );
        assert!(!payload.to_string().contains("lease expired before"));
        assert!(!payload.to_string().contains("should-not-appear.test"));
    }

    #[tokio::test]
    async fn harness_lease_work_is_bounded_and_not_serialized() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicUsize::new(0));
        let concurrency = 3;

        for_each_bounded(0..9, concurrency, {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            let completed = Arc::clone(&completed);
            move |_| {
                let active = Arc::clone(&active);
                let peak = Arc::clone(&peak);
                let completed = Arc::clone(&completed);
                async move {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    completed.fetch_add(1, Ordering::SeqCst);
                }
            }
        })
        .await;

        assert_eq!(completed.load(Ordering::SeqCst), 9);
        assert_eq!(peak.load(Ordering::SeqCst), concurrency);
    }
}
