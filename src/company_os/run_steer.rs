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

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;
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
    sender: mpsc::Sender<String>,
    accepts_steer: bool,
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
                write!(f, "steer text must be non-empty and at most {MAX_STEER_BYTES} bytes")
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
}

impl Drop for SteerSession {
    fn drop(&mut self) {
        lock().remove(&self.run_id);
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
pub fn register(run_id: Uuid, accepts_steer: bool) -> (SteerSession, mpsc::Receiver<String>) {
    let (sender, rx) = mpsc::channel(STEER_QUEUE_DEPTH);
    lock().insert(
        run_id,
        LiveRun {
            sender,
            accepts_steer,
        },
    );
    (SteerSession { run_id }, rx)
}

/// Queues `text` for delivery to a live run.
///
/// # Errors
///
/// [`SteerError`] when the payload is unusable or no live run can take it. The
/// caller must surface the refusal rather than reporting success.
pub fn deliver(run_id: Uuid, text: &str) -> Result<(), SteerError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_STEER_BYTES {
        return Err(SteerError::InvalidPayload);
    }
    let sender = {
        let registry = lock();
        let live = registry.get(&run_id).ok_or(SteerError::NoLiveSession)?;
        if !live.accepts_steer {
            return Err(SteerError::Unsupported);
        }
        live.sender.clone()
    };
    sender
        .try_send(trimmed.to_string())
        .map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => SteerError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => SteerError::SessionClosed,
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

#[derive(Deserialize)]
pub struct SteerBody {
    pub text: String,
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
    Extension(_admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SteerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Company OS is not configured",
        ));
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let (actor, auth) =
        super::work_package_governance::resolve_admin_principal_tx(
            &mut tx,
            company_id,
            &headers,
            "",
            "operator",
        )
        .await?;
    if auth
        .as_ref()
        .and_then(|value| value.get("auth_mode"))
        .and_then(Value::as_str)
        != Some("principal_token")
    {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "steering a running agent requires an authenticated principal token",
        ));
    }

    // The run must belong to this company and still be running. Steering a
    // finished run would mint a receipt for guidance nothing can act on.
    let run: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT task_id, status FROM agent_runs WHERE company_id = $1 AND id = $2",
    )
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

    deliver(run_id, &body.text).map_err(|error| {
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
            "text": super::work_package_governance::redact_text(&body.text),
        });
        if let Err(error) =
            super::execution_log::append(&pool, task_id, company_id, STEER_RECEIPT_ACTION, &actor, payload)
                .await
        {
            tracing::error!(target: "hsm_worker_receipts", %error, %run_id, "steer receipt failed");
        }
    }

    Ok(Json(json!({ "delivered": true, "run_id": run_id })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/runs/:run_id/steer",
        post(post_run_steer),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn a_registered_run_receives_steer_text_in_order() {
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, true);

        deliver(run, "first").expect("delivered");
        deliver(run, "  second  ").expect("delivered");

        assert_eq!(rx.recv().await.as_deref(), Some("first"));
        // Trimmed on the way in, so the worker never sees operator whitespace.
        assert_eq!(rx.recv().await.as_deref(), Some("second"));
    }

    #[test]
    fn steering_an_unknown_run_is_refused_not_silently_dropped() {
        assert_eq!(deliver(Uuid::new_v4(), "hello"), Err(SteerError::NoLiveSession));
    }

    /// A worker that cannot take a mid-run turn must produce a distinct refusal.
    /// Reporting success here would be the worst outcome: the operator believes
    /// the agent was redirected while it carries on with the original task.
    #[test]
    fn a_run_whose_worker_cannot_take_a_turn_is_refused_as_unsupported() {
        let run = Uuid::new_v4();
        let (_session, mut rx) = register(run, false);

        assert_eq!(deliver(run, "change course"), Err(SteerError::Unsupported));
        // Distinguishable from an unknown run — the run IS live.
        assert!(is_live(run));
        assert_eq!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    }

    /// The guard is the whole safety story: if a run's registration outlived it,
    /// an operator would be told a dead run had accepted their guidance.
    #[test]
    fn dropping_the_session_makes_the_run_unsteerable() {
        let run = Uuid::new_v4();
        let (session, _rx) = register(run, true);
        assert!(is_live(run));
        drop(session);
        assert!(!is_live(run));
        assert_eq!(deliver(run, "hello"), Err(SteerError::NoLiveSession));
    }

    #[test]
    fn empty_and_oversized_payloads_are_refused() {
        let run = Uuid::new_v4();
        let (_session, _rx) = register(run, true);
        assert_eq!(deliver(run, "   "), Err(SteerError::InvalidPayload));
        let huge = "x".repeat(MAX_STEER_BYTES + 1);
        assert_eq!(deliver(run, &huge), Err(SteerError::InvalidPayload));
    }

    #[test]
    fn a_run_that_never_drains_refuses_rather_than_growing_unbounded() {
        let run = Uuid::new_v4();
        let (_session, _rx) = register(run, true);
        for index in 0..STEER_QUEUE_DEPTH {
            deliver(run, &format!("steer {index}")).expect("within queue depth");
        }
        assert_eq!(deliver(run, "one too many"), Err(SteerError::QueueFull));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_redispatched_attempt_supersedes_the_previous_registration() {
        let run = Uuid::new_v4();
        let (_first, mut first_rx) = register(run, true);
        let (_second, mut second_rx) = register(run, true);

        deliver(run, "to the live attempt").expect("delivered");

        assert_eq!(second_rx.recv().await.as_deref(), Some("to the live attempt"));
        // The superseded loop sees its channel close rather than stealing work.
        assert_eq!(first_rx.recv().await, None);
    }
}
