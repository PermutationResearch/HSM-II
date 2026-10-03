//! Detached tool work for governed runs (bead `hsm-runtime-parity-sagent-5pxt.1`).
//!
//! One process-wide [`MemoryDetachHost`] backs every AgentChat executor in
//! this server. The executor is rebuilt per turn, so detached work and its
//! landed results must outlive any single executor: they are keyed by the
//! run's deterministic session id, which [`agent_chat_session_id`] derives
//! from the company and run ids exactly as the AgentChat runtime does.
//!
//! Authority boundaries:
//! - Only the runtime-control handler calls [`request_detach`] and
//!   [`request_undetach`], after transport admission and the run lock. This
//!   module never reads a principal.
//! - A detach is accepted only for a call the executor is currently racing
//!   or already detached; anything else is a typed refusal, never a claimed
//!   effect.
//! - Cancelling a run aborts its detached work ([`cancel_run`]) so no tool
//!   outlives the run that admitted it.

use hsm_agent_transport::{DetachRequestError, MemoryDetachHost, RunningDetachedCall};
use std::sync::OnceLock;
use uuid::Uuid;

mod durable;
pub use durable::{
    DELIVERY_ACK_EVENT, DELIVERY_CLAIM_EVENT, DurableDetachHost, LANDING_EVENT,
    wait_for_durable_completion,
};
pub(crate) use durable::{claim_provider_inputs_tx, persist_landing_tx};

/// The session id the AgentChat runtime uses for a run. Every executor built
/// for the run, and every control aimed at it, must agree on this key.
#[must_use]
pub fn agent_chat_session_id(company_id: Uuid, run_id: Uuid) -> String {
    format!("company-chat-{company_id}-{run_id}")
}

/// The process-wide host. Cheap to clone; clones share the registry.
#[must_use]
pub fn host() -> MemoryDetachHost {
    static HOST: OnceLock<MemoryDetachHost> = OnceLock::new();
    HOST.get_or_init(MemoryDetachHost::new).clone()
}

/// Why a runtime control could not reach detached work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetachDispatchError {
    /// No executor is racing this call and nothing detached is known for it.
    NoLiveDetachableCall,
    /// The host knows the call but refused the request.
    Refused(DetachRequestError),
}

impl DetachDispatchError {
    /// Stable refusal code for the runtime-control receipt.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoLiveDetachableCall => "no_live_detachable_call",
            Self::Refused(DetachRequestError::AlreadyRequested) => "tool_call_already_detaching",
            Self::Refused(DetachRequestError::NotDetached) => "tool_call_not_detached",
        }
    }
}

impl std::fmt::Display for DetachDispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveDetachableCall => write!(
                f,
                "no live executor is racing this tool call and nothing detached is known for it"
            ),
            Self::Refused(error) => write!(f, "{error}"),
        }
    }
}

/// Snapshot returned with an accepted detach/undetach control.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct DetachedWorkSnapshot {
    pub session_id: String,
    pub running_detached: Vec<RunningDetachedCall2>,
}

/// Serializable projection of [`RunningDetachedCall`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RunningDetachedCall2 {
    pub call_id: String,
    pub tool_name: String,
}

impl From<RunningDetachedCall> for RunningDetachedCall2 {
    fn from(call: RunningDetachedCall) -> Self {
        Self {
            call_id: call.call_id,
            tool_name: call.tool_name,
        }
    }
}

fn snapshot(session_id: String) -> DetachedWorkSnapshot {
    let running_detached = host()
        .running_calls(&session_id)
        .into_iter()
        .map(Into::into)
        .collect();
    DetachedWorkSnapshot {
        session_id,
        running_detached,
    }
}

/// Stop waiting on `call_id` in the run's live executor. Accepted only while
/// an executor is racing that exact call.
pub fn request_detach(
    company_id: Uuid,
    run_id: Uuid,
    call_id: &str,
    reason: &str,
) -> Result<DetachedWorkSnapshot, DetachDispatchError> {
    let session_id = agent_chat_session_id(company_id, run_id);
    let host = host();
    if !host.knows(&session_id, call_id) {
        return Err(DetachDispatchError::NoLiveDetachableCall);
    }
    host.request_detach(&session_id, call_id, reason)
        .map_err(DetachDispatchError::Refused)?;
    Ok(snapshot(session_id))
}

/// Wait on a detached call again: the run's next model call is held until
/// `call_id` lands. Accepted for a call that is running detached or has
/// landed and not yet been delivered.
pub fn request_undetach(
    company_id: Uuid,
    run_id: Uuid,
    call_id: &str,
) -> Result<DetachedWorkSnapshot, DetachDispatchError> {
    let session_id = agent_chat_session_id(company_id, run_id);
    let host = host();
    if !host.knows(&session_id, call_id) {
        return Err(DetachDispatchError::NoLiveDetachableCall);
    }
    host.request_undetach(&session_id, call_id)
        .map_err(DetachDispatchError::Refused)?;
    Ok(snapshot(session_id))
}

/// Detached calls still running for the run.
#[must_use]
pub fn running(company_id: Uuid, run_id: Uuid) -> Vec<RunningDetachedCall2> {
    snapshot(agent_chat_session_id(company_id, run_id)).running_detached
}

/// Abort every detached call of the run and drop undelivered landings.
/// Returns how many running calls were aborted.
pub fn cancel_run(company_id: Uuid, run_id: Uuid) -> usize {
    host().cancel_session(&agent_chat_session_id(company_id, run_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_agent_transport::{DetachedWork, DetachedWorkHost};

    #[tokio::test]
    async fn a_detach_for_an_unknown_call_is_refused_not_recorded() {
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        assert_eq!(
            request_detach(company_id, run_id, "call-x", "operator"),
            Err(DetachDispatchError::NoLiveDetachableCall)
        );
        assert_eq!(
            request_undetach(company_id, run_id, "call-x"),
            Err(DetachDispatchError::NoLiveDetachableCall)
        );
        assert!(!host().knows(&agent_chat_session_id(company_id, run_id), "call-x"));
    }

    #[tokio::test]
    async fn a_detach_reaches_only_the_run_that_is_racing_the_call() {
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let other_run = Uuid::new_v4();
        let session_id = agent_chat_session_id(company_id, run_id);
        let host = host();
        // Simulate the executor racing `call-1` for this run only.
        let racing = tokio::spawn({
            let host = host.clone();
            let session_id = session_id.clone();
            async move { host.detach_requested(&session_id, "call-1").await }
        });
        tokio::task::yield_now().await;
        assert_eq!(
            request_detach(company_id, other_run, "call-1", "operator"),
            Err(DetachDispatchError::NoLiveDetachableCall)
        );
        let accepted = request_detach(company_id, run_id, "call-1", "operator").unwrap();
        assert_eq!(accepted.session_id, session_id);
        assert_eq!(racing.await.unwrap(), "operator");
        assert_eq!(
            request_detach(company_id, run_id, "call-1", "again"),
            Err(DetachDispatchError::Refused(
                DetachRequestError::AlreadyRequested
            ))
        );
    }

    #[tokio::test]
    async fn cancelling_the_run_aborts_its_detached_work() {
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let session_id = agent_chat_session_id(company_id, run_id);
        let handle = tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            hsm_agent_tools::ToolExecution::text("never")
        });
        host().accept(DetachedWork {
            session_id: session_id.clone(),
            turn: 1,
            call_id: "call-1".into(),
            tool_name: "slow".into(),
            reason: "operator".into(),
            handle,
        });
        assert_eq!(
            running(company_id, run_id),
            vec![RunningDetachedCall2 {
                call_id: "call-1".into(),
                tool_name: "slow".into()
            }]
        );
        assert_eq!(cancel_run(company_id, run_id), 1);
        assert!(running(company_id, run_id).is_empty());
    }
}
