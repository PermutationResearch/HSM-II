//! Company OS adapter for the provider-neutral replayable session kernel.
//!
//! The runtime crate owns the reducer and its invariants. Company OS owns
//! tenancy, task/run identity, admission, approvals, spend, and persistence.
//! This module only binds those authorities together at an explicit seam; it
//! does not introduce a second session ledger or database representation.

use hsm_agent_runtime::session_kernel::{
    SessionAggregate, SessionError, SessionEvent, SessionId, SessionProjectionSnapshot,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Durable Company OS identity associated with a replayable runtime session.
///
/// The session id is intentionally separate from the run id: a run can be
/// retried or forked while the provider-neutral session journal remains the
/// replay source for its views.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompanySessionBinding {
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Uuid,
    pub session_id: SessionId,
}

impl CompanySessionBinding {
    pub fn new(
        company_id: Uuid,
        task_id: Option<Uuid>,
        run_id: Uuid,
        session_id: impl Into<String>,
    ) -> Result<Self, SessionError> {
        Ok(Self {
            company_id,
            task_id,
            run_id,
            session_id: SessionId::new(session_id)?,
        })
    }
}

/// Replays a Company OS journal slice through the canonical runtime reducer.
///
/// Callers should obtain the event slice from the existing run/session ledger;
/// this function is deliberately pure and performs no database or provider
/// work.
pub fn replay(
    binding: &CompanySessionBinding,
    events: impl IntoIterator<Item = SessionEvent>,
) -> Result<SessionAggregate, SessionError> {
    SessionAggregate::replay(binding.session_id.as_str(), events)
}

/// Produces the typed read model shared by Console, terminal, remote, and
/// inspector adapters.
#[must_use]
pub fn project(aggregate: &SessionAggregate) -> SessionProjectionSnapshot {
    aggregate.projection_snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_agent_runtime::session_kernel::{SessionEventKind, TerminalState};

    #[test]
    fn binding_replays_and_projects_without_creating_a_second_store() {
        let binding = CompanySessionBinding::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            Uuid::new_v4(),
            "session-1",
        )
        .unwrap();
        let events = vec![
            SessionEvent::new(
                1,
                "company_os",
                SessionEventKind::Opened {
                    surface: "worker".into(),
                    max_active_jobs: 1,
                    max_director_depth: 1,
                },
            ),
            SessionEvent::new(
                2,
                "company_os",
                SessionEventKind::Terminal {
                    terminal: TerminalState::completed(serde_json::json!({"ok": true})),
                },
            ),
        ];
        let aggregate = replay(&binding, events).unwrap();
        let projection = project(&aggregate);
        assert_eq!(projection.session_id, "session-1");
        assert!(projection.is_terminal());
        assert_eq!(projection.watermark, 2);
    }
}
