//! Live steer: deliver operator guidance into a worker run that is already
//! executing.
//!
//! ## Why this exists as a registry
//!
//! A contained worker has no inbound network path — the lane's sandbox denies
//! it — so the only way to reach a running worker is the stdio channel its run
//! loop already owns. That loop is deep inside a spawned task, unreachable from
//! an HTTP handler, so the two are joined by the smallest thing that works: a
//! process-global map from `run_id` to a bounded sender the loop drains.
//!
//! Registration is RAII ([`SteerSession`]), so a panicking or cancelled run
//! cannot leave a stale entry that would make a dead run look steerable.
//!
//! ## What this is not
//!
//! It is not durable and not a queue. A steer either reaches a live run now or
//! is refused, so an operator is never told their guidance landed when it did
//! not. Durability is the caller's job: [`super::execution_log`] records the
//! delivered steer as run evidence.
//!
//! ## Live attach (the outbound half)
//!
//! The same registry idea runs in the other direction: a run's loop publishes
//! its output into an [`hsm_session_mux::Session`] registered under the run
//! id, and any number of operators attach read-only over SSE — scrollback
//! first, then the live tail, with loss always reported (see the mux crate's
//! three properties). Attaching grants no input path: guidance still goes
//! through the steer endpoint's own authority checks.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event as SseEvent, KeepAlive, Sse},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::console::ConsoleState;

/// Longest single steer accepted. Guidance is a sentence or a paragraph; a
/// larger payload is a misuse of the channel, not a long instruction.
pub const MAX_STEER_BYTES: usize = 16 * 1024;

/// In-flight steers held for one run before the loop drains them. Bounded so a
/// flooding caller cannot grow host memory; a full queue refuses rather than
/// blocks the HTTP handler.
const STEER_QUEUE_DEPTH: usize = 16;

/// A live run and whether its worker can actually act on guidance.
///
/// Steerability is a property of the worker, not of the host: a vendor CLI with
/// no streaming-input mode cannot take a mid-run turn no matter how cleanly we
/// deliver the frame. Recording it here lets the API refuse honestly instead of
/// reporting a delivery the CLI will discard.
struct LiveRun {
    sender: mpsc::Sender<SteerInput>,
    accepts_steer: bool,
    rule_revision: u64,
    registration_id: Uuid,
    cancel: Arc<dyn Fn() -> bool + Send + Sync>,
    cancel_queued: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Bumped by `cancel_queued`. Every [`SteerInput`] stamps the generation
    /// live at the moment it was enqueued (see [`SteerInput::generation`]);
    /// [`SteerReceiver`] silently discards any input whose stamp predates the
    /// current generation instead of delivering it to the worker.
    cancel_generation: Arc<AtomicU64>,
}

/// One worker input. Rule controls carry an acknowledgment that the worker
/// resolves only after its frame has been written to the child process.
#[derive(Debug)]
pub struct SteerInput {
    text: String,
    rule_ack: Option<oneshot::Sender<Result<(), RuleInterventionError>>>,
    rule_commit: Option<(Uuid, Uuid, u64)>,
    _delivery_guard: Option<OwnedMutexGuard<()>>,
    /// `LiveRun::cancel_generation` as observed at the moment this input was
    /// enqueued. [`SteerReceiver`] discards the input instead of delivering
    /// it once a later `cancel_queued` has advanced the run's generation
    /// past this value.
    generation: u64,
}

impl SteerInput {
    fn plain(text: String, generation: u64) -> Self {
        Self {
            text,
            rule_ack: None,
            rule_commit: None,
            _delivery_guard: None,
            generation,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn acknowledge(self, result: Result<(), RuleInterventionError>) {
        // Commit independently of the HTTP future: a client disconnect after
        // the write must not leave the worker on a revision the host forgot.
        let result = if result.is_ok() {
            match self.rule_commit {
                Some((run_id, registration_id, revision)) => {
                    let mut registry = lock();
                    match registry.get_mut(&run_id) {
                        Some(live) if live.registration_id == registration_id => {
                            live.rule_revision = revision;
                            Ok(())
                        }
                        _ => Err(RuleInterventionError::SessionClosed),
                    }
                }
                None => Ok(()),
            }
        } else {
            result
        };
        if let Some(ack) = self.rule_ack {
            let _ = ack.send(result);
        }
    }

    /// Resolve this input as discarded by a `cancel_queued` request instead
    /// of delivering it to the worker. Plain steer text carries no
    /// acknowledgment, so this is a no-op for it; a rule intervention's
    /// caller learns its intervention will not be applied, the same outcome
    /// it would see from any other queue-closing failure.
    fn discard_as_cancelled(self) {
        self.acknowledge(Err(RuleInterventionError::SessionClosed));
    }
}

impl std::ops::Deref for SteerInput {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

type Registry = Mutex<HashMap<Uuid, LiveRun>>;

fn registry() -> &'static Registry {
    static SESSIONS: OnceLock<Registry> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<Uuid, LiveRun>> {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

type DeliveryBoundaries = Mutex<HashMap<Uuid, Weak<AsyncMutex<()>>>>;

fn delivery_boundaries() -> &'static DeliveryBoundaries {
    static BOUNDARIES: OnceLock<DeliveryBoundaries> = OnceLock::new();
    BOUNDARIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Acquires the process-local ordering boundary for one run.
///
/// This does not inspect the live-session registry, so taking it before
/// authorization does not disclose whether a run is active. The weak registry
/// also means idle run ids leave no permanently retained mutex behind.
async fn acquire_delivery_boundary(run_id: Uuid) -> OwnedMutexGuard<()> {
    let boundary = {
        let mut boundaries = delivery_boundaries()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(boundary) = boundaries.get(&run_id).and_then(Weak::upgrade) {
            boundary
        } else {
            let boundary = Arc::new(AsyncMutex::new(()));
            boundaries.insert(run_id, Arc::downgrade(&boundary));
            boundary
        }
    };
    boundary.lock_owned().await
}

/// Why a steer could not be delivered. Every variant is a refusal — there is no
/// "probably delivered".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteerError {
    /// No run with this id is currently executing on this host.
    NoLiveSession,
    /// The run is shutting down and no longer draining its steer queue.
    SessionClosed,
    /// The run has not drained its queue; refusing rather than unbounded growth.
    QueueFull,
    /// The payload was empty or exceeded [`MAX_STEER_BYTES`].
    InvalidPayload,
    /// This run's worker has no way to accept a mid-run turn, so guidance would
    /// be discarded. Refused rather than delivered-and-dropped.
    Unsupported,
}

impl std::fmt::Display for SteerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveSession => write!(f, "no live run session to steer"),
            Self::SessionClosed => write!(f, "run session is shutting down"),
            Self::QueueFull => write!(f, "run has not drained its steer queue"),
            Self::InvalidPayload => {
                write!(
                    f,
                    "steer text must be non-empty and at most {MAX_STEER_BYTES} bytes"
                )
            }
            Self::Unsupported => {
                write!(f, "this run's worker cannot accept guidance mid-run")
            }
        }
    }
}

impl std::error::Error for SteerError {}

/// Registration handle for one live run. Dropping it deregisters the run, so a
/// panic or cancellation cannot leave a dead run advertised as steerable.
#[derive(Debug)]
pub struct SteerSession {
    run_id: Uuid,
    registration_id: Uuid,
}

impl Drop for SteerSession {
    fn drop(&mut self) {
        let mut registry = lock();
        if registry
            .get(&self.run_id)
            .is_some_and(|live| live.registration_id == self.registration_id)
        {
            registry.remove(&self.run_id);
        }
    }
}

/// Receiver returned by [`register`] / [`register_with_cancel`]. It wraps the
/// raw channel so `cancel_queued` can discard already-queued input by
/// generation instead of relying on FIFO delivery order: a plain
/// `mpsc::Receiver` would still hand the consumer everything queued ahead of
/// a cancellation marker before ever observing it, so the "already queued"
/// input it was supposed to discard would be delivered anyway.
pub struct SteerReceiver {
    inner: mpsc::Receiver<SteerInput>,
    cancel_generation: Arc<AtomicU64>,
}

impl SteerReceiver {
    /// Await the next input that was not discarded by a `cancel_queued`
    /// request issued at-or-after it was enqueued. Stale input is resolved
    /// via [`SteerInput::discard_as_cancelled`] and skipped transparently, so
    /// a caller sees exactly the same `Some(input)` / `None` shape a plain
    /// `mpsc::Receiver::recv` would have produced.
    pub async fn recv(&mut self) -> Option<SteerInput> {
        loop {
            let input = self.inner.recv().await?;
            if input.generation < self.cancel_generation.load(Ordering::Acquire) {
                input.discard_as_cancelled();
                continue;
            }
            return Some(input);
        }
    }

    /// Non-blocking variant with the same discard behavior as [`Self::recv`].
    pub fn try_recv(&mut self) -> Result<SteerInput, mpsc::error::TryRecvError> {
        loop {
            let input = self.inner.try_recv()?;
            if input.generation < self.cancel_generation.load(Ordering::Acquire) {
                input.discard_as_cancelled();
                continue;
            }
            return Ok(input);
        }
    }
}

/// Registers `run_id` as live and returns the receiver its run loop drains.
///
/// `accepts_steer` records whether this run's worker can act on a mid-run turn.
/// Registering with `false` still tracks the run as live, so an operator gets
/// "this worker cannot be steered" rather than "no such run".
///
/// A second registration for the same run replaces the first: a re-dispatched
/// attempt is the live one, and the superseded loop's sender simply closes.
#[must_use]
pub fn register(run_id: Uuid, accepts_steer: bool) -> (SteerSession, SteerReceiver) {
    register_with_cancel(run_id, accepts_steer, Arc::new(|| false))
}

/// Registers a live run with a host-owned cancellation callback. The callback
/// is invoked only after the registry confirms that this exact attempt is
/// still live, so an old run cannot cancel a replacement attempt.
pub fn register_with_cancel(
    run_id: Uuid,
    accepts_steer: bool,
    cancel: Arc<dyn Fn() -> bool + Send + Sync>,
) -> (SteerSession, SteerReceiver) {
    let (sender, rx) = mpsc::channel(STEER_QUEUE_DEPTH);
    let cancel_generation = Arc::new(AtomicU64::new(0));
    let cancel_generation_for_receiver = Arc::clone(&cancel_generation);
    let cancel_generation_for_queue_cancel = Arc::clone(&cancel_generation);
    let registration_id = Uuid::new_v4();
    lock().insert(
        run_id,
        LiveRun {
            sender,
            accepts_steer,
            rule_revision: 0,
            registration_id,
            cancel,
            // Bumping the generation takes effect immediately and cannot fail
            // on a full queue the way enqueuing one more message could: any
            // input already stamped with an older generation is discarded by
            // `SteerReceiver` the next time it is dequeued, regardless of how
            // many other messages are queued ahead of or behind it.
            cancel_queued: Arc::new(move || {
                cancel_generation_for_queue_cancel.fetch_add(1, Ordering::AcqRel);
                true
            }),
            cancel_generation,
        },
    );
    (
        SteerSession {
            run_id,
            registration_id,
        },
        SteerReceiver {
            inner: rx,
            cancel_generation: cancel_generation_for_receiver,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelError {
    NoLiveSession,
    SessionClosed,
}

impl std::fmt::Display for CancelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveSession => write!(f, "no live run session to cancel"),
            Self::SessionClosed => write!(f, "run session is shutting down"),
        }
    }
}

impl std::error::Error for CancelError {}

/// Requests cancellation of the currently registered attempt. A successful
/// return means the host cancellation capability accepted the request; the
/// worker still owns the durable terminal transition.
pub fn cancel(run_id: Uuid) -> Result<bool, CancelError> {
    let callback = {
        let registry = lock();
        let live = registry.get(&run_id).ok_or(CancelError::NoLiveSession)?;
        Arc::clone(&live.cancel)
    };
    if callback() {
        Ok(true)
    } else {
        Err(CancelError::SessionClosed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuedCancelError {
    NoLiveSession,
    QueueFull,
    SessionClosed,
}

impl std::fmt::Display for QueuedCancelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveSession => write!(f, "no live run session to cancel queued input"),
            Self::QueueFull => write!(f, "run input queue is full"),
            Self::SessionClosed => write!(f, "run session is shutting down"),
        }
    }
}

impl std::error::Error for QueuedCancelError {}

/// Advances the run's cancel generation so [`SteerReceiver`] discards
/// already queued steering/input messages instead of delivering them.
///
/// This does not enqueue anything: it takes effect immediately and for every
/// input already sitting in the queue, regardless of how many are ahead of
/// each other, so it cannot be defeated by FIFO ordering or refused because
/// the queue happens to be full.
pub fn cancel_queued(run_id: Uuid) -> Result<bool, QueuedCancelError> {
    let callback = {
        let registry = lock();
        let live = registry
            .get(&run_id)
            .ok_or(QueuedCancelError::NoLiveSession)?;
        Arc::clone(&live.cancel_queued)
    };
    if callback() {
        Ok(true)
    } else {
        Err(QueuedCancelError::QueueFull)
    }
}

/// Sends after the caller has acquired this run's delivery boundary.
fn deliver_while_ordered(run_id: Uuid, text: &str) -> Result<(), SteerError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_STEER_BYTES {
        return Err(SteerError::InvalidPayload);
    }
    // Keep the registry mutex through the non-blocking send. Registration,
    // deregistration, and delivery therefore agree on the exact live attempt;
    // the per-run async boundary held by the caller orders concurrent sends.
    let registry = lock();
    let live = registry.get(&run_id).ok_or(SteerError::NoLiveSession)?;
    if !live.accepts_steer {
        return Err(SteerError::Unsupported);
    }
    let generation = live.cancel_generation.load(Ordering::Acquire);
    live.sender
        .try_send(SteerInput::plain(trimmed.to_string(), generation))
        .map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => SteerError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => SteerError::SessionClosed,
        })
}

/// Queues `text` for ordered delivery to a live run.
///
/// # Errors
///
/// [`SteerError`] when the payload is unusable or no live run can take it. The
/// caller must surface the refusal rather than reporting success.
pub async fn deliver(run_id: Uuid, text: &str) -> Result<(), SteerError> {
    let _boundary = acquire_delivery_boundary(run_id).await;
    deliver_while_ordered(run_id, text)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredRuleIntervention {
    pub revision: u64,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleInterventionError {
    NoLiveSession,
    SessionClosed,
    QueueFull,
    InvalidPayload,
    Unsupported,
    RevisionConflict { expected: u64, received: u64 },
}

impl std::fmt::Display for RuleInterventionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveSession => write!(formatter, "no live run session to intervene"),
            Self::SessionClosed => write!(formatter, "run session is shutting down"),
            Self::QueueFull => write!(formatter, "run has not drained its intervention queue"),
            Self::InvalidPayload => write!(formatter, "stream rule intervention is invalid"),
            Self::Unsupported => write!(
                formatter,
                "this run's worker cannot accept rules during an active stream"
            ),
            Self::RevisionConflict { expected, received } => write!(
                formatter,
                "stream rule revision conflict: expected {expected}, received {received}"
            ),
        }
    }
}

impl std::error::Error for RuleInterventionError {}

/// Delivers one typed rule mutation at the same ordered boundary as ordinary
/// steering. The revision advances only after the worker confirms a successful
/// frame write. A closed worker or failed write cannot manufacture a revision.
pub async fn deliver_rule_intervention(
    run_id: Uuid,
    intervention: super::runtime_control_protocol::StreamRuleIntervention,
) -> Result<DeliveredRuleIntervention, RuleInterventionError> {
    intervention
        .validate()
        .map_err(|_| RuleInterventionError::InvalidPayload)?;
    let boundary = acquire_delivery_boundary(run_id).await;
    let (ack_tx, ack_rx) = oneshot::channel();
    let revision = {
        let registry = lock();
        let live = registry
            .get(&run_id)
            .ok_or(RuleInterventionError::NoLiveSession)?;
        if !live.accepts_steer {
            return Err(RuleInterventionError::Unsupported);
        }
        if live.rule_revision != intervention.expected_revision {
            return Err(RuleInterventionError::RevisionConflict {
                expected: live.rule_revision,
                received: intervention.expected_revision,
            });
        }
        let revision = live.rule_revision.saturating_add(1);
        let generation = live.cancel_generation.load(Ordering::Acquire);
        live.sender
            .try_send(SteerInput {
                text: intervention.render_for_worker(revision),
                rule_ack: Some(ack_tx),
                rule_commit: Some((run_id, live.registration_id, revision)),
                _delivery_guard: Some(boundary),
                generation,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => RuleInterventionError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => RuleInterventionError::SessionClosed,
            })?;
        revision
    };
    ack_rx
        .await
        .map_err(|_| RuleInterventionError::SessionClosed)??;
    Ok(DeliveredRuleIntervention {
        revision,
        digest: intervention.digest(),
    })
}

/// Whether a run is currently steerable on this host. Advisory only — a run can
/// terminate between this check and a [`deliver`] call.
#[must_use]
pub fn is_live(run_id: Uuid) -> bool {
    lock().contains_key(&run_id)
}

/// Receipt action for a delivered steer. Recorded on the run's task so the
/// guidance an agent acted on is reconstructable after the fact.
pub const STEER_RECEIPT_ACTION: &str = "run_steer_delivered";

const MAX_STEER_FOCUS_BYTES: usize = 2 * 1024;
const MAX_STEER_LIST_ITEMS: usize = 8;
const MAX_STEER_LIST_ITEM_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
enum SteerBriefError {
    Empty,
    FocusTooLong,
    TooManyItems(&'static str),
    ItemTooLong(&'static str),
    BriefTooLong,
}

impl std::fmt::Display for SteerBriefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "steer text or focus is required"),
            Self::FocusTooLong => write!(
                f,
                "steer focus must be at most {MAX_STEER_FOCUS_BYTES} bytes"
            ),
            Self::TooManyItems(field) => write!(
                f,
                "steer {field} accepts at most {MAX_STEER_LIST_ITEMS} items"
            ),
            Self::ItemTooLong(field) => write!(
                f,
                "each steer {field} item must be at most {MAX_STEER_LIST_ITEM_BYTES} bytes"
            ),
            Self::BriefTooLong => write!(f, "the rendered steer brief is too large"),
        }
    }
}

impl std::error::Error for SteerBriefError {}

/// Additive structured guidance for the live steer seam. `text` remains the
/// legacy field; the optional fields make an operator's intended focus and
/// exit conditions explicit without creating a second control authority.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerBody {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub done_when: Vec<String>,
}

impl SteerBody {
    fn render(&self) -> Result<String, SteerBriefError> {
        let text = self.text.as_deref().map(str::trim).unwrap_or_default();
        let focus = self.focus.as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() && focus.is_empty() {
            return Err(SteerBriefError::Empty);
        }
        if focus.len() > MAX_STEER_FOCUS_BYTES {
            return Err(SteerBriefError::FocusTooLong);
        }
        validate_steer_items("constraints", &self.constraints)?;
        validate_steer_items("done_when", &self.done_when)?;

        let mut sections = Vec::new();
        if !text.is_empty() {
            sections.push(text.to_owned());
        }
        if !focus.is_empty() {
            sections.push(format!("Focus:\n{focus}"));
        }
        append_steer_section(&mut sections, "Constraints", &self.constraints);
        append_steer_section(&mut sections, "Done when", &self.done_when);
        let rendered = sections.join("\n\n");
        if rendered.len() > MAX_STEER_BYTES {
            return Err(SteerBriefError::BriefTooLong);
        }
        Ok(rendered)
    }
}

fn validate_steer_items(field: &'static str, items: &[String]) -> Result<(), SteerBriefError> {
    if items.len() > MAX_STEER_LIST_ITEMS {
        return Err(SteerBriefError::TooManyItems(field));
    }
    if items
        .iter()
        .any(|item| item.trim().len() > MAX_STEER_LIST_ITEM_BYTES)
    {
        return Err(SteerBriefError::ItemTooLong(field));
    }
    Ok(())
}

fn append_steer_section(sections: &mut Vec<String>, title: &str, items: &[String]) {
    let items: Vec<String> = items
        .iter()
        .map(|item| format!("- {}", item.trim()))
        .filter(|item| item != "- ")
        .collect();
    if !items.is_empty() {
        sections.push(format!("{title}:\n{}", items.join("\n")));
    }
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

/// Delivers operator guidance into a running agent.
///
/// Steering injects instructions an autonomous agent will act on, so it is
/// authorized like moderation rather than like a read: an authenticated
/// operator principal is required, and a claimed actor alone is refused.
///
/// Delivery is verified, not assumed. If no live session accepts the text the
/// call fails — the operator is never told guidance landed when it did not.
async fn post_run_steer(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    // Required: this is what puts the route under verified mutation admission
    // and makes it visible to the mutation-auth inventory. A POST without it
    // is an unauthenticated hole the inventory cannot see.
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SteerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Company OS is not configured",
        ));
    };

    // Take the effect boundary before authorization so concurrent requests for
    // this run cannot commit in one order and enqueue in another. It reveals no
    // liveness state and holds no database resource.
    let _delivery_boundary = acquire_delivery_boundary(run_id).await;
    admission.require_company(company_id)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, auth) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if auth.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "steering a running agent requires an authenticated principal token",
        ));
    }

    // The run must belong to this company and still be running. Steering a
    // finished run would mint a receipt for guidance nothing can act on.
    let run: Option<(Option<Uuid>, String)> =
        sqlx::query_as("SELECT task_id, status FROM agent_runs WHERE company_id = $1 AND id = $2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;

    let (task_id, status) =
        run.ok_or_else(|| api_error(StatusCode::NOT_FOUND, "run not found for this company"))?;
    if status != "running" {
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("run is {status}; only a running agent can be steered"),
        ));
    }

    let rendered = body
        .render()
        .map_err(|error| api_error(StatusCode::BAD_REQUEST, error.to_string()))?;
    deliver_while_ordered(run_id, &rendered).map_err(|error| {
        let status = match error {
            SteerError::InvalidPayload => StatusCode::BAD_REQUEST,
            SteerError::Unsupported => StatusCode::NOT_IMPLEMENTED,
            SteerError::NoLiveSession | SteerError::SessionClosed => StatusCode::CONFLICT,
            SteerError::QueueFull => StatusCode::TOO_MANY_REQUESTS,
        };
        api_error(status, error.to_string())
    })?;

    // Receipt only after delivery succeeded, and redacted like every other
    // agent-visible payload.
    if let Some(task_id) = task_id {
        let payload = json!({
            "run_id": run_id,
            "text": super::work_package_governance::redact_text(&rendered),
        });
        let mut receipt_tx = pool
            .begin()
            .await
            .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        if let Err(error) = super::execution_log::append_tx(
            &mut receipt_tx,
            task_id,
            company_id,
            STEER_RECEIPT_ACTION,
            &actor,
            payload.clone(),
        )
        .await
        {
            let _ = receipt_tx.rollback().await;
            tracing::error!(target: "hsm_worker_receipts", %error, %run_id, "steer task receipt failed");
        } else if let Err((_status, response)) = super::tool_catalog::record_governed_receipt_tx(
            &mut receipt_tx,
            company_id,
            &actor,
            STEER_RECEIPT_ACTION,
            "agent_run",
            &run_id.to_string(),
            payload,
            &auth,
        )
        .await
        {
            let _ = receipt_tx.rollback().await;
            tracing::error!(target: "hsm_worker_receipts", %run_id, detail = ?response.0, "steer governance receipt failed");
        } else if let Err(error) = receipt_tx.commit().await {
            tracing::error!(target: "hsm_worker_receipts", %error, %run_id, "steer receipt transaction failed");
        }
    }

    Ok(Json(json!({ "delivered": true, "run_id": run_id })))
}

// ── Durable nudges ────────────────────────────────────────────────────────────
//
// The governed complement to steer, per the ratified design
// (claudedocs/AGENT_STEER_GOVERNANCE_DESIGN.md): steer stays the operator's
// immediate, non-durable interrupt; a nudge is written to `run_nudges` first,
// so guidance to a parked task survives and is delivered when a run over the
// task next drains its seam. Send and delivery are separate ledger facts.

/// Pending nudges held per task. Beyond this the sender is refused rather
/// than growing unbounded state — a producer that outruns the drain by this
/// much is misusing the channel. (The design sketch said oldest-drop; refusal
/// is stricter and never silently discards guidance already accepted.)
pub const MAX_PENDING_NUDGES_PER_TASK: i64 = 32;
/// How many nudges one drain claims at once.
const NUDGE_DRAIN_BATCH: i64 = 8;
/// How often a live worker loop checks for pending nudges.
pub const NUDGE_POLL_SECS: u64 = 15;

pub const NUDGE_SENT_ACTION: &str = "run_nudge_sent";
pub const NUDGE_DELIVERED_ACTION: &str = "run_nudge_delivered";

/// Who is allowed to nudge which task. Callers attest the sender; this type
/// carries only the authority *claim*, which [`send_nudge`] verifies against
/// the spawn ledger before accepting anything.
#[derive(Clone, Copy, Debug)]
pub enum NudgeAuthority {
    /// A run claiming ancestry over the target task: accepted only when the
    /// spawn ledger records `source_run_id` as the task's direct parent run
    /// or its tree root.
    ParentRun { source_run_id: Uuid },
    /// An attested in-process system principal (e.g. the SCM observer).
    /// There is deliberately no HTTP surface minting this.
    System,
}

#[derive(Debug)]
pub enum NudgeError {
    /// Empty or over [`MAX_STEER_BYTES`].
    InvalidPayload,
    /// The claimed authority does not hold for this task.
    NotAuthorized,
    /// The task already holds [`MAX_PENDING_NUDGES_PER_TASK`] undelivered nudges.
    PendingFull,
    Db(sqlx::Error),
}

impl std::fmt::Display for NudgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPayload => write!(
                f,
                "nudge text must be non-empty and at most {MAX_STEER_BYTES} bytes"
            ),
            Self::NotAuthorized => write!(f, "sender is not authorized to nudge this task"),
            Self::PendingFull => write!(f, "task has too many undelivered nudges"),
            Self::Db(error) => write!(f, "nudge storage failed: {error}"),
        }
    }
}

impl std::error::Error for NudgeError {}

impl From<sqlx::Error> for NudgeError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

/// Accepts a nudge for `task_id`, durably, with a `run_nudge_sent` receipt in
/// the same transaction. Refusals are loud: an unauthorized or over-quota
/// sender is never told their guidance was accepted.
pub async fn send_nudge(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    sender: &str,
    authority: NudgeAuthority,
    text: &str,
) -> Result<Uuid, NudgeError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_STEER_BYTES {
        return Err(NudgeError::InvalidPayload);
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let (authority_label, source_run_id) = match authority {
        NudgeAuthority::ParentRun { source_run_id } => {
            let is_ancestor: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM company_os_subagent_spawns
                       WHERE company_id = $1 AND child_task_id = $2
                         AND (parent_run_id = $3 OR root_run_id = $3))"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(source_run_id)
            .fetch_one(&mut *tx)
            .await?;
            if !is_ancestor {
                return Err(NudgeError::NotAuthorized);
            }
            ("parent_run", Some(source_run_id))
        }
        NudgeAuthority::System => ("system", None),
    };
    let body = super::work_package_governance::redact_text(trimmed);

    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM run_nudges WHERE company_id=$1 AND task_id=$2 AND delivered_at IS NULL",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending >= MAX_PENDING_NUDGES_PER_TASK {
        return Err(NudgeError::PendingFull);
    }
    let nudge_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO run_nudges (company_id, task_id, sender, authority, source_run_id, body)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(sender.trim())
    .bind(authority_label)
    .bind(source_run_id)
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;
    super::execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        NUDGE_SENT_ACTION,
        sender.trim(),
        json!({
            "nudge_id": nudge_id,
            "authority": authority_label,
            "source_run_id": source_run_id,
            "text": body,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(nudge_id)
}

/// A claimed nudge, ready for injection into a live worker.
pub struct ClaimedNudge {
    pub id: Uuid,
    pub sender: String,
    pub authority: String,
    pub body: String,
}

impl ClaimedNudge {
    /// How the guidance is framed to the worker: attributed advisory content
    /// from its recorded source — never synthetic operator input.
    #[must_use]
    pub fn as_worker_text(&self) -> String {
        format!(
            "[nudge from {} via {}] {}",
            self.sender, self.authority, self.body
        )
    }
}

/// Claims up to a batch of pending nudges for `task_id`, stamping them
/// delivered to `run_id` and receipting each in the same transaction.
///
/// Claim-then-inject is at-most-once by design: a nudge claimed by a run that
/// dies before acting on it stays recorded as delivered to that exact run —
/// an auditable fact — rather than being redelivered and possibly acted on
/// twice. `FOR UPDATE SKIP LOCKED` keeps concurrent attempts (forked runs)
/// from double-claiming.
pub async fn claim_pending_nudges(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Result<Vec<ClaimedNudge>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        r#"UPDATE run_nudges SET delivered_at = clock_timestamp(), delivered_run_id = $3
           WHERE id IN (
               SELECT id FROM run_nudges
               WHERE company_id = $1 AND task_id = $2 AND delivered_at IS NULL
               ORDER BY created_at
               LIMIT $4
               FOR UPDATE SKIP LOCKED)
           RETURNING id, sender, authority, body"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(NUDGE_DRAIN_BATCH)
    .fetch_all(&mut *tx)
    .await?;
    for (id, sender, authority, _) in &rows {
        super::execution_log::append_tx(
            &mut tx,
            task_id,
            company_id,
            NUDGE_DELIVERED_ACTION,
            sender,
            json!({ "nudge_id": id, "authority": authority, "run_id": run_id }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(|(id, sender, authority, body)| ClaimedNudge {
            id,
            sender,
            authority,
            body,
        })
        .collect())
}

// ── Live output attach ────────────────────────────────────────────────────────

/// Replayable history per run. Large enough to show how a run got where it is;
/// bounded so a chatty run cannot grow host memory (eviction is reported).
const OUTPUT_SCROLLBACK_BYTES: usize = 256 * 1024;
/// How far a viewer may lag (in chunks) before it loses output and is told so.
const OUTPUT_FANOUT_CHUNKS: usize = 512;
/// Live output is a preview. Keep a complete line for redaction, then omit the
/// whole line if it grows beyond this bound; publishing a prefix could expose
/// a credential whose identifying suffix has not arrived yet.
const OUTPUT_LINE_PREVIEW_BYTES: usize = 16 * 1024;
const OUTPUT_LINE_OMITTED: &str = "[output omitted: line exceeded 16 KiB live preview limit]";

/// Receipt actions for the observation ledger: who watched which run, when,
/// and when they stopped. Attach is read-only; the receipt is the point.
pub const ATTACH_OPENED_ACTION: &str = "run_attach_opened";
pub const ATTACH_CLOSED_ACTION: &str = "run_attach_closed";

struct LiveOutput {
    session: Arc<hsm_session_mux::Session>,
    registration_id: Uuid,
}

type OutputRegistry = Mutex<HashMap<Uuid, LiveOutput>>;

fn output_registry() -> &'static OutputRegistry {
    static OUTPUTS: OnceLock<OutputRegistry> = OnceLock::new();
    OUTPUTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn output_lock() -> std::sync::MutexGuard<'static, HashMap<Uuid, LiveOutput>> {
    output_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The producer half of a run's live output. RAII like [`SteerSession`]: any
/// exit path drops it, deregistering the run and closing every attached
/// viewer with an explicit `Closed` rather than a silent stall.
pub struct OutputSession {
    run_id: Uuid,
    registration_id: Uuid,
    session: Arc<hsm_session_mux::Session>,
    /// Per-stream partial lines. Publishing whole lines is what lets
    /// [`redact_text`](super::work_package_governance::redact_text) see a
    /// credential before any viewer can — deltas are too small to match.
    buffers: Mutex<HashMap<&'static str, OutputLineBuffer>>,
}

#[derive(Default)]
struct OutputLineBuffer {
    text: String,
    skipping_oversized_line: bool,
}

impl OutputSession {
    /// Append streamed text, publishing each completed line redacted.
    pub fn publish_text(&self, stream: &'static str, text: &str) {
        let mut buffers = self
            .buffers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let buffer = buffers.entry(stream).or_default();
        for fragment in text.split_inclusive('\n') {
            let (content, ends_line) = match fragment.strip_suffix('\n') {
                Some(content) => (content, true),
                None => (fragment, false),
            };
            if !buffer.skipping_oversized_line {
                if content.len() > OUTPUT_LINE_PREVIEW_BYTES.saturating_sub(buffer.text.len()) {
                    buffer.text.clear();
                    buffer.skipping_oversized_line = true;
                    self.publish_redacted(stream, OUTPUT_LINE_OMITTED);
                } else {
                    buffer.text.push_str(content);
                }
            }
            if ends_line {
                if !buffer.skipping_oversized_line {
                    self.publish_redacted(stream, &std::mem::take(&mut buffer.text));
                }
                buffer.skipping_oversized_line = false;
            }
        }
    }

    /// Publish one complete line immediately (tool markers, notices).
    pub fn publish_line(&self, stream: &'static str, line: &str) {
        self.publish_redacted(
            stream,
            if line.len() > OUTPUT_LINE_PREVIEW_BYTES {
                OUTPUT_LINE_OMITTED
            } else {
                line
            },
        );
    }

    fn publish_redacted(&self, stream: &'static str, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        let redacted = super::work_package_governance::redact_text(line);
        let encoded = json!({ "s": stream, "t": redacted }).to_string();
        self.session.publish(hsm_session_mux::Bytes::from(encoded));
    }

    fn flush_all(&self) {
        let drained: Vec<(&'static str, OutputLineBuffer)> = {
            let mut buffers = self
                .buffers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            buffers.drain().collect()
        };
        for (stream, buffer) in drained {
            if !buffer.skipping_oversized_line && !buffer.text.trim().is_empty() {
                self.publish_redacted(stream, &buffer.text);
            }
        }
    }
}

impl Drop for OutputSession {
    fn drop(&mut self) {
        self.flush_all();
        let mut registry = output_lock();
        if registry
            .get(&self.run_id)
            .is_some_and(|live| live.registration_id == self.registration_id)
        {
            registry.remove(&self.run_id);
        }
        // Dropping our Arc — with the registry entry gone — is what closes
        // attached viewers: the mux broadcast sender lives in the Session.
    }
}

/// Registers a live output session for `run_id`. A second registration
/// replaces the first, mirroring [`register_with_cancel`]: the re-dispatched
/// attempt is the live one and superseded viewers see `Closed`.
#[must_use]
pub fn register_output(run_id: Uuid) -> OutputSession {
    let session = Arc::new(hsm_session_mux::Session::new(
        OUTPUT_SCROLLBACK_BYTES,
        OUTPUT_FANOUT_CHUNKS,
    ));
    let registration_id = Uuid::new_v4();
    output_lock().insert(
        run_id,
        LiveOutput {
            session: Arc::clone(&session),
            registration_id,
        },
    );
    OutputSession {
        run_id,
        registration_id,
        session,
        buffers: Mutex::new(HashMap::new()),
    }
}

/// Attach a read-only viewer to a live run's output, or `None` when no run
/// with this id is publishing on this host. The returned attachment holds no
/// reference to the session, so a viewer can never keep a finished run alive.
#[must_use]
pub fn attach_output(run_id: Uuid) -> Option<hsm_session_mux::Attachment> {
    let registry = output_lock();
    registry.get(&run_id).map(|live| live.session.attach())
}

/// Appends an attach/detach observation receipt on the run's task, best
/// effort: a failed receipt is logged loudly, never silently swallowed into a
/// successful stream.
async fn append_attach_receipt(
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    action: &'static str,
    actor: &str,
    payload: Value,
) {
    let result = async {
        let mut tx = pool.begin().await?;
        super::execution_log::append_tx(&mut tx, task_id, company_id, action, actor, payload)
            .await?;
        tx.commit().await
    }
    .await;
    if let Err(error) = result {
        tracing::error!(target: "hsm_worker_receipts", %error, %task_id, action, "run attach receipt failed");
    }
}

/// Detach receipt guard: fires on every stream end — graceful close, client
/// disconnect, or handler drop — from a spawned task, since `Drop` is sync.
struct DetachReceipt {
    pool: sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    actor: String,
}

impl Drop for DetachReceipt {
    fn drop(&mut self) {
        let pool = self.pool.clone();
        let (task_id, company_id, run_id) = (self.task_id, self.company_id, self.run_id);
        let actor = std::mem::take(&mut self.actor);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                append_attach_receipt(
                    &pool,
                    task_id,
                    company_id,
                    ATTACH_CLOSED_ACTION,
                    &actor,
                    json!({ "run_id": run_id }),
                )
                .await;
            });
        }
    }
}

/// `GET /api/company/companies/:company_id/runs/:run_id/attach`
///
/// Read-only SSE attach to a live run's output: one `attached` event carrying
/// replay metadata, the redacted scrollback, then the live tail. Loss is
/// explicit (`gap` events), and the stream ends with `closed` when the run's
/// loop drops its producer. Requires an authenticated read principal — raw
/// run output is sensitive even redacted — and both ends of the observation
/// are receipted on the run's task.
async fn get_run_attach(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<
    Sse<impl futures_util::Stream<Item = Result<SseEvent, std::convert::Infallible>>>,
    (StatusCode, Json<Value>),
> {
    use futures_util::StreamExt as _;

    let Some(pool) = st.company_db.clone() else {
        return Err(api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Company OS is not configured",
        ));
    };
    let actor =
        super::http_ops::require_company_read_principal(&pool, company_id, &headers).await?;

    let run: Option<(Option<Uuid>, String)> =
        sqlx::query_as("SELECT task_id, status FROM agent_runs WHERE company_id = $1 AND id = $2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&pool)
            .await
            .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let (task_id, status) =
        run.ok_or_else(|| api_error(StatusCode::NOT_FOUND, "run not found for this company"))?;

    let Some(attachment) = attach_output(run_id) else {
        // Honest refusal, mirroring steer: a run that is not publishing on
        // this host has nothing to attach to — including finished runs.
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("run is {status} with no live output session on this host"),
        ));
    };

    let detach = task_id.map(|task_id| DetachReceipt {
        pool: pool.clone(),
        task_id,
        company_id,
        run_id,
        actor: actor.clone(),
    });
    if let Some(task_id) = task_id {
        append_attach_receipt(
            &pool,
            task_id,
            company_id,
            ATTACH_OPENED_ACTION,
            &actor,
            json!({
                "run_id": run_id,
                "replayed_chunks": attachment.replay.len(),
                "evicted_before_attach": attachment.evicted_before_attach,
            }),
        )
        .await;
    }

    let opening = SseEvent::default().event("attached").data(
        json!({
            "run_id": run_id,
            "replayed_chunks": attachment.replay.len(),
            "evicted_before_attach": attachment.evicted_before_attach,
        })
        .to_string(),
    );
    let replay: Vec<SseEvent> = attachment
        .replay
        .iter()
        .map(|chunk| {
            SseEvent::default()
                .event("output")
                .data(String::from_utf8_lossy(&chunk.bytes))
        })
        .collect();

    // `detach` rides in the unfold state so the receipt fires exactly when the
    // stream is dropped, however that happens.
    let live = futures_util::stream::unfold(
        (Some(attachment), detach),
        |(attachment, detach)| async move {
            let mut attachment = attachment?;
            match attachment.next().await {
                hsm_session_mux::Event::Output(chunk) => Some((
                    Ok(SseEvent::default()
                        .event("output")
                        .data(String::from_utf8_lossy(&chunk.bytes))),
                    (Some(attachment), detach),
                )),
                hsm_session_mux::Event::Gap { skipped } => Some((
                    Ok(SseEvent::default()
                        .event("gap")
                        .data(json!({ "skipped": skipped }).to_string())),
                    (Some(attachment), detach),
                )),
                hsm_session_mux::Event::Closed => Some((
                    Ok(SseEvent::default().event("closed").data("{}")),
                    (None, detach),
                )),
            }
        },
    );
    let stream = futures_util::stream::iter(
        std::iter::once(opening)
            .chain(replay)
            .map(Ok::<_, std::convert::Infallible>),
    )
    .chain(live);

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runs/:run_id/steer",
            post(post_run_steer),
        )
        .route(
            "/api/company/companies/:company_id/runs/:run_id/attach",
            get(get_run_attach),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn a_registered_run_receives_steer_text_in_order() {
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, true);

        deliver(run, "first").await.expect("delivered");
        deliver(run, "  second  ").await.expect("delivered");

        assert_eq!(rx.recv().await.as_deref(), Some("first"));
        // Trimmed on the way in, so the worker never sees operator whitespace.
        assert_eq!(rx.recv().await.as_deref(), Some("second"));
    }

    #[test]
    fn structured_focus_renders_as_attributed_operator_guidance() {
        let body: SteerBody = serde_json::from_value(json!({
            "text": "Keep working in the current workspace",
            "focus": "Fix the failing migration test",
            "constraints": ["Do not change the public API"],
            "done_when": ["The focused test passes"]
        }))
        .expect("valid focus brief wire shape");

        assert_eq!(
            body.render().expect("valid focus brief"),
            "Keep working in the current workspace\n\nFocus:\nFix the failing migration test\n\nConstraints:\n- Do not change the public API\n\nDone when:\n- The focused test passes"
        );
    }

    #[test]
    fn empty_structured_focus_is_refused() {
        let body = SteerBody {
            text: None,
            focus: Some("  ".into()),
            constraints: Vec::new(),
            done_when: Vec::new(),
        };

        assert_eq!(body.render(), Err(SteerBriefError::Empty));
    }

    #[test]
    fn structured_focus_lists_are_bounded() {
        let body = SteerBody {
            text: None,
            focus: Some("focus".into()),
            constraints: (0..=MAX_STEER_LIST_ITEMS)
                .map(|index| format!("constraint {index}"))
                .collect(),
            done_when: Vec::new(),
        };

        assert_eq!(
            body.render(),
            Err(SteerBriefError::TooManyItems("constraints"))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn steering_an_unknown_run_is_refused_not_silently_dropped() {
        assert_eq!(
            deliver(Uuid::new_v4(), "hello").await,
            Err(SteerError::NoLiveSession)
        );
    }

    /// A worker that cannot take a mid-run turn must produce a distinct refusal.
    /// Reporting success here would be the worst outcome: the operator believes
    /// the agent was redirected while it carries on with the original task.
    #[tokio::test(flavor = "current_thread")]
    async fn a_run_whose_worker_cannot_take_a_turn_is_refused_as_unsupported() {
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, false);

        assert_eq!(
            deliver(run, "change course").await,
            Err(SteerError::Unsupported)
        );
        // Distinguishable from an unknown run — the run IS live.
        assert!(is_live(run));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }

    /// The guard is the whole safety story: if a run's registration outlived it,
    /// an operator would be told a dead run had accepted their guidance.
    #[tokio::test(flavor = "current_thread")]
    async fn dropping_the_session_makes_the_run_unsteerable() {
        let run = Uuid::new_v4();
        let (session, _rx) = register(run, true);
        assert!(is_live(run));
        drop(session);
        assert!(!is_live(run));
        assert_eq!(deliver(run, "hello").await, Err(SteerError::NoLiveSession));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn empty_and_oversized_payloads_are_refused() {
        let run = Uuid::new_v4();
        let (_session, _rx) = register(run, true);
        assert_eq!(deliver(run, "   ").await, Err(SteerError::InvalidPayload));
        let huge = "x".repeat(MAX_STEER_BYTES + 1);
        assert_eq!(deliver(run, &huge).await, Err(SteerError::InvalidPayload));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_run_cancellation_invokes_the_host_capability_once() {
        let run = Uuid::new_v4();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled_for_callback = cancelled.clone();
        let (session, _rx) = register_with_cancel(
            run,
            true,
            std::sync::Arc::new(move || {
                !cancelled_for_callback.swap(true, std::sync::atomic::Ordering::AcqRel)
            }),
        );
        assert_eq!(cancel(run), Ok(true));
        assert_eq!(cancel(run), Err(CancelError::SessionClosed));
        assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
        drop(session);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_run_can_request_queued_input_cancellation() {
        // Regression: `cancel_queued` used to enqueue a trailing sentinel on
        // the same FIFO channel, so whatever was already queued ahead of it
        // (like "queued guidance" here) was still delivered to the worker
        // before the sentinel -- and therefore before cancellation -- was
        // ever observed. The fix discards already-queued input by generation
        // instead, so the first thing the run loop actually receives after a
        // `cancel_queued` must be whatever was sent *after* it, never the
        // input that was supposed to be cancelled.
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, true);
        deliver(run, "queued guidance")
            .await
            .expect("queued guidance");
        assert_eq!(cancel_queued(run), Ok(true));
        deliver(run, "guidance after cancel")
            .await
            .expect("guidance after cancel");
        assert_eq!(
            rx.recv().await.as_deref(),
            Some("guidance after cancel"),
            "input queued before cancel_queued must be discarded, not delivered"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_run_that_never_drains_refuses_rather_than_growing_unbounded() {
        let run = Uuid::new_v4();
        let (_session, _rx) = register(run, true);
        for index in 0..STEER_QUEUE_DEPTH {
            deliver(run, &format!("steer {index}"))
                .await
                .expect("within queue depth");
        }
        assert_eq!(
            deliver(run, "one too many").await,
            Err(SteerError::QueueFull)
        );
    }

    async fn nudge_task(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Nudge Co', '/tmp/run-nudge-test', '{}')
               RETURNING id"#,
        )
        .bind(format!("nudge-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number)
               VALUES ($1, 'Nudge target', 'in_progress', 1)
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        (company_id, task_id)
    }

    /// The durable half of the design: guidance sent while no run is live
    /// stays pending, and the next run's drain claims it exactly once, with
    /// send and delivery as separate task-ledger facts.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_nudge_to_a_parked_task_is_claimed_by_the_next_run(pool: sqlx::PgPool) {
        let (company_id, task_id) = nudge_task(&pool).await;
        let nudge_id = send_nudge(
            &pool,
            company_id,
            task_id,
            "scm-observer",
            NudgeAuthority::System,
            "CI failed on branch feat/x: fix the build before continuing",
        )
        .await
        .expect("accepted");

        let run_id = Uuid::new_v4();
        let claimed = claim_pending_nudges(&pool, company_id, task_id, run_id)
            .await
            .expect("claimed");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, nudge_id);
        assert_eq!(claimed[0].sender, "scm-observer");
        assert!(claimed[0]
            .as_worker_text()
            .starts_with("[nudge from scm-observer via system]"));

        // Exactly once: a second drain sees nothing.
        let again = claim_pending_nudges(&pool, company_id, task_id, run_id)
            .await
            .expect("second drain");
        assert!(again.is_empty());

        // Send and delivery are both ledger facts.
        for action in [NUDGE_SENT_ACTION, NUDGE_DELIVERED_ACTION] {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type=$3",
            )
            .bind(company_id)
            .bind(task_id)
            .bind(action)
            .fetch_one(&pool)
            .await
            .expect("receipt count");
            assert_eq!(count, 1, "{action} must be receipted exactly once");
        }
    }

    /// The authority claim is verified against the spawn ledger, not trusted:
    /// a run that never spawned this task cannot nudge it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_unrelated_run_cannot_claim_parent_authority(pool: sqlx::PgPool) {
        let (company_id, task_id) = nudge_task(&pool).await;
        let refused = send_nudge(
            &pool,
            company_id,
            task_id,
            "rogue-agent",
            NudgeAuthority::ParentRun {
                source_run_id: Uuid::new_v4(),
            },
            "do something else",
        )
        .await;
        assert!(matches!(refused, Err(NudgeError::NotAuthorized)));
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_nudges WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(stored, 0, "a refused nudge must not be stored");
    }

    /// Bounded pending: beyond the cap the sender is refused loudly rather
    /// than guidance being silently dropped or state growing unbounded.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn pending_nudges_are_bounded_per_task(pool: sqlx::PgPool) {
        let (company_id, task_id) = nudge_task(&pool).await;
        for index in 0..MAX_PENDING_NUDGES_PER_TASK {
            send_nudge(
                &pool,
                company_id,
                task_id,
                "scm-observer",
                NudgeAuthority::System,
                &format!("update {index}"),
            )
            .await
            .expect("within cap");
        }
        let refused = send_nudge(
            &pool,
            company_id,
            task_id,
            "scm-observer",
            NudgeAuthority::System,
            "one too many",
        )
        .await;
        assert!(matches!(refused, Err(NudgeError::PendingFull)));
    }

    /// Redaction happens before the insert: the store never holds the secret.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_nudge_body_is_redacted_before_it_is_stored(pool: sqlx::PgPool) {
        let (company_id, task_id) = nudge_task(&pool).await;
        let secret = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        send_nudge(
            &pool,
            company_id,
            task_id,
            "scm-observer",
            NudgeAuthority::System,
            &format!("rotate {secret} now"),
        )
        .await
        .expect("accepted");
        let stored: String = sqlx::query_scalar("SELECT body FROM run_nudges WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("body");
        assert!(
            !stored.contains(secret),
            "secret reached the store: {stored}"
        );
        assert!(stored.contains("rotate"), "prose destroyed: {stored}");
    }

    /// The attach round trip: a viewer arriving mid-run replays what it
    /// missed, then follows live, and sees Closed when the run's loop ends.
    #[tokio::test(flavor = "current_thread")]
    async fn an_attached_viewer_replays_history_then_follows_live_then_sees_closed() {
        let run = Uuid::new_v4();
        let output = register_output(run);
        output.publish_text("assistant", "hello world\npartial");

        let mut viewer = attach_output(run).expect("run is publishing");
        // Only the completed line is visible; the partial stays buffered.
        assert_eq!(viewer.replay.len(), 1);
        let first: Value = serde_json::from_slice(&viewer.replay[0].bytes).expect("json line");
        assert_eq!(first["s"], "assistant");
        assert_eq!(first["t"], "hello world");

        output.publish_text("assistant", " line\n");
        match viewer.next().await {
            hsm_session_mux::Event::Output(chunk) => {
                let event: Value = serde_json::from_slice(&chunk.bytes).expect("json line");
                assert_eq!(event["t"], "partial line");
            }
            other => panic!("expected live output, got {other:?}"),
        }

        drop(output);
        assert!(attach_output(run).is_none(), "deregistered on drop");
        assert!(matches!(
            viewer.next().await,
            hsm_session_mux::Event::Closed
        ));
    }

    /// The redaction choke point: a credential must be scrubbed before the
    /// line reaches scrollback, so no viewer — present or future — sees it.
    #[tokio::test(flavor = "current_thread")]
    async fn published_output_is_redacted_before_any_viewer_can_see_it() {
        let run = Uuid::new_v4();
        let output = register_output(run);
        let secret = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        output.publish_text("assistant", &format!("token is {secret} — rotating\n"));

        let viewer = attach_output(run).expect("run is publishing");
        let line = String::from_utf8_lossy(&viewer.replay[0].bytes).into_owned();
        assert!(
            !line.contains(secret),
            "credential reached a viewer: {line}"
        );
        assert!(line.contains("rotating"), "prose was destroyed: {line}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn multi_megabyte_line_is_omitted_and_following_output_survives() {
        let run = Uuid::new_v4();
        let output = register_output(run);
        let huge = "x".repeat(2 * 1024 * 1024);
        let started = std::time::Instant::now();
        output.publish_text("assistant", &huge);
        output.publish_text("assistant", "\nnext line\n");
        let ingest = started.elapsed();

        let replay_started = std::time::Instant::now();
        let viewer = attach_output(run).expect("run is publishing");
        let replay = replay_started.elapsed();
        let events: Vec<Value> = viewer
            .replay
            .iter()
            .map(|chunk| serde_json::from_slice(&chunk.bytes).expect("json line"))
            .collect();
        let replay_bytes: usize = viewer.replay.iter().map(|chunk| chunk.bytes.len()).sum();
        eprintln!(
            "2 MiB newline-free output: ingest={ingest:?}, attach={replay:?}, replay_bytes={replay_bytes}"
        );
        assert_eq!(events.len(), 2, "oversized line should produce one marker");
        assert_eq!(events[0]["t"], OUTPUT_LINE_OMITTED);
        assert_eq!(events[1]["t"], "next line");
        assert!(replay_bytes < 1024, "retained {replay_bytes} bytes");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn oversized_credential_split_across_deltas_is_never_published() {
        let run = Uuid::new_v4();
        let output = register_output(run);
        output.publish_text("assistant", "ghp_");
        output.publish_text("assistant", &"A".repeat(OUTPUT_LINE_PREVIEW_BYTES));
        output.publish_text("assistant", "\n");

        let viewer = attach_output(run).expect("run is publishing");
        assert_eq!(viewer.replay.len(), 1, "one omission marker per line");
        let event: Value = serde_json::from_slice(&viewer.replay[0].bytes).expect("json line");
        assert_eq!(event["t"], OUTPUT_LINE_OMITTED);
    }

    /// Dropping the producer flushes buffered partial lines first: the tail of
    /// a run that ended mid-line still reaches the transcript.
    #[tokio::test(flavor = "current_thread")]
    async fn dropping_the_output_session_flushes_the_partial_line() {
        let run = Uuid::new_v4();
        let output = register_output(run);
        output.publish_text("assistant", "unterminated tail");
        let mut viewer = attach_output(run).expect("run is publishing");
        assert!(viewer.replay.is_empty(), "partial not yet published");
        drop(output);
        match viewer.next().await {
            hsm_session_mux::Event::Output(chunk) => {
                let event: Value = serde_json::from_slice(&chunk.bytes).expect("json line");
                assert_eq!(event["t"], "unterminated tail");
            }
            other => panic!("expected flushed tail, got {other:?}"),
        }
        assert!(matches!(
            viewer.next().await,
            hsm_session_mux::Event::Closed
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn attaching_to_an_unknown_run_is_refused_not_empty() {
        assert!(attach_output(Uuid::new_v4()).is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_redispatched_attempt_supersedes_the_previous_registration() {
        let run = Uuid::new_v4();
        let (_first, mut first_rx) = register(run, true);
        let (_second, mut second_rx) = register(run, true);

        deliver(run, "to the live attempt")
            .await
            .expect("delivered");

        assert_eq!(
            second_rx.recv().await.as_deref(),
            Some("to the live attempt")
        );
        // The superseded loop sees its channel close rather than stealing work.
        assert!(first_rx.recv().await.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn concurrent_deliveries_wait_on_one_per_run_boundary() {
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, true);
        let first = acquire_delivery_boundary(run).await;

        let second = acquire_delivery_boundary(run);
        tokio::pin!(second);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut second)
                .await
                .is_err(),
            "the second delivery must wait for the first run boundary",
        );
        deliver_while_ordered(run, "first").expect("first delivered");
        drop(first);
        let second = tokio::time::timeout(std::time::Duration::from_secs(1), second)
            .await
            .expect("second boundary released");
        deliver_while_ordered(run, "second").expect("second delivered");
        drop(second);

        assert_eq!(rx.recv().await.as_deref(), Some("first"));
        assert_eq!(rx.recv().await.as_deref(), Some("second"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dropping_a_superseded_session_does_not_remove_the_live_attempt() {
        let run = Uuid::new_v4();
        let (old_session, mut old_rx) = register(run, true);
        let (_live_session, mut live_rx) = register(run, true);
        drop(old_session);

        deliver(run, "still live").await.expect("delivered");
        assert!(old_rx.recv().await.is_none());
        assert_eq!(live_rx.recv().await.as_deref(), Some("still live"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn handler_revalidates_the_admitted_principal_before_delivery(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('run-steer-admission','Run steer admission') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Steer task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed run");
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'steer-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed delegation grantor");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'steer-operator','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed steer principal");
        let token = format!("hsmp_steer_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'steer-operator',$2,'steer-root','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("seed principal token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'steer-root','steer-operator',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("seed tasks delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-run-steer-admission"),
            Some(pool.clone()),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "steer-operator".to_string(),
            platform_authority: false,
        };
        let (_session, mut receiver) = register(run_id, true);

        let delivered = post_run_steer(
            State(state.clone()),
            Path((company_id, run_id)),
            headers.clone(),
            Extension(admission),
            Json(SteerBody {
                text: Some("take the verified path".to_string()),
                focus: Some("repair the failing test".to_string()),
                constraints: vec!["keep the public API unchanged".to_string()],
                done_when: vec!["the focused test passes".to_string()],
            }),
        )
        .await
        .expect("verified steer delivered");
        assert_eq!(delivered.0["delivered"], true);
        assert_eq!(
            receiver.recv().await.as_deref(),
            Some(
                "take the verified path\n\nFocus:\nrepair the failing test\n\nConstraints:\n- keep the public API unchanged\n\nDone when:\n- the focused test passes"
            )
        );
        let receipt_actor: String = sqlx::query_scalar(
            "SELECT actor FROM task_events WHERE task_id=$1 AND event_type=$2 ORDER BY seq DESC LIMIT 1",
        )
        .bind(task_id)
        .bind(STEER_RECEIPT_ACTION)
        .fetch_one(&pool)
        .await
        .expect("steer receipt");
        assert_eq!(receipt_actor, "steer-operator");

        let forged = post_run_steer(
            State(state),
            Path((company_id, run_id)),
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "forged-operator".to_string(),
                platform_authority: false,
            }),
            Json(SteerBody {
                text: Some("should not land".to_string()),
                focus: None,
                constraints: Vec::new(),
                done_when: Vec::new(),
            }),
        )
        .await
        .expect_err("admitted identity mismatch must fail closed");
        assert_eq!(forged.0, StatusCode::UNAUTHORIZED);
        assert!(
            matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "refused guidance must not reach the worker queue",
        );
    }
}
