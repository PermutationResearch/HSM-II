//! Sealed launch authority for the canonical native-worker boundary.
//!
//! Public adapters may carry caller-shaped execution options, but they may not
//! assemble independent optional branch, subagent, tenant, surface, and
//! principal fields.  Each constructor below represents one admitted origin
//! and binds those fields into a combination the executor can consume.

use super::ExecuteTaskWorkerBody;
use crate::company_os::http_ops::VerifiedTurnContext;
use crate::company_os::run_fork_execution::BranchExecutionDispatch;
use crate::company_os::subagent_delegation::SubagentExecutionDispatch;
use hsm_agent_runtime::RuntimeSurface;
use uuid::Uuid;

#[derive(Clone, Debug)]
enum RunOrigin {
    Console(VerifiedTurnContext),
    Scheduler,
    Native,
    Branch {
        dispatch: BranchExecutionDispatch,
        turn_context: VerifiedTurnContext,
    },
    Subagent {
        dispatch: SubagentExecutionDispatch,
        turn_context: VerifiedTurnContext,
    },
}

/// Server-derived authority to attempt exactly one task-bound worker launch.
///
/// This is deliberately not deserializable and has no fieldwise constructor.
/// The run and generation are still minted/fenced by the durable admission
/// transaction; this value protects the adapter-to-admission boundary.
#[derive(Clone, Debug)]
pub(crate) struct RunAuthority {
    company_id: Uuid,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
    runtime_surface: RuntimeSurface,
    origin: RunOrigin,
}

pub(super) struct RunAuthorityParts {
    pub(super) company_id: Uuid,
    pub(super) task_id: Uuid,
    pub(super) body: ExecuteTaskWorkerBody,
    pub(super) runtime_surface: RuntimeSurface,
    pub(super) branch: Option<BranchExecutionDispatch>,
    pub(super) subagent: Option<SubagentExecutionDispatch>,
    pub(super) turn_context: Option<VerifiedTurnContext>,
}

impl RunAuthority {
    pub(crate) fn console(
        company_id: Uuid,
        task_id: Uuid,
        body: ExecuteTaskWorkerBody,
        turn_context: VerifiedTurnContext,
    ) -> Self {
        Self {
            company_id,
            task_id,
            body,
            runtime_surface: RuntimeSurface::Console,
            origin: RunOrigin::Console(turn_context),
        }
    }

    pub(crate) fn scheduler(company_id: Uuid, task_id: Uuid, body: ExecuteTaskWorkerBody) -> Self {
        Self {
            company_id,
            task_id,
            body,
            runtime_surface: RuntimeSurface::Console,
            origin: RunOrigin::Scheduler,
        }
    }

    pub(crate) fn native(company_id: Uuid, task_id: Uuid, body: ExecuteTaskWorkerBody) -> Self {
        Self {
            company_id,
            task_id,
            body,
            runtime_surface: RuntimeSurface::NativeWorker,
            origin: RunOrigin::Native,
        }
    }

    pub(crate) fn branch(
        dispatch: BranchExecutionDispatch,
        body: ExecuteTaskWorkerBody,
        turn_context: VerifiedTurnContext,
    ) -> Self {
        Self {
            company_id: dispatch.company_id,
            task_id: dispatch.branch_task_id,
            body,
            runtime_surface: RuntimeSurface::Console,
            origin: RunOrigin::Branch {
                dispatch,
                turn_context,
            },
        }
    }

    pub(crate) fn subagent(
        dispatch: SubagentExecutionDispatch,
        body: ExecuteTaskWorkerBody,
        turn_context: VerifiedTurnContext,
    ) -> Self {
        Self {
            company_id: dispatch.company_id,
            task_id: dispatch.child_task_id,
            body,
            runtime_surface: RuntimeSurface::Console,
            origin: RunOrigin::Subagent {
                dispatch,
                turn_context,
            },
        }
    }

    pub(super) fn company_id(&self) -> Uuid {
        self.company_id
    }

    pub(super) fn task_id(&self) -> Uuid {
        self.task_id
    }

    pub(super) fn runtime_surface(&self) -> RuntimeSurface {
        self.runtime_surface
    }

    /// Best-effort requested-actor attribution for refusal receipts. Branch
    /// and subagent dispatches carry an immutable actor; other origins only
    /// have the caller's claim, resolved before admission mints any identity.
    pub(super) fn requested_actor(&self) -> Option<String> {
        match &self.origin {
            RunOrigin::Branch { dispatch, .. } => Some(dispatch.actor.clone()),
            RunOrigin::Subagent { dispatch, .. } => Some(dispatch.actor.clone()),
            RunOrigin::Console(_) | RunOrigin::Scheduler | RunOrigin::Native => self
                .body
                .actor
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }
    }

    pub(super) fn into_parts(self) -> RunAuthorityParts {
        let (branch, subagent, turn_context) = match self.origin {
            RunOrigin::Console(context) => (None, None, Some(context)),
            RunOrigin::Scheduler | RunOrigin::Native => (None, None, None),
            RunOrigin::Branch {
                dispatch,
                turn_context,
            } => (Some(dispatch), None, Some(turn_context)),
            RunOrigin::Subagent {
                dispatch,
                turn_context,
            } => (None, Some(dispatch), Some(turn_context)),
        };
        RunAuthorityParts {
            company_id: self.company_id,
            task_id: self.task_id,
            body: self.body,
            runtime_surface: self.runtime_surface,
            branch,
            subagent,
            turn_context,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduler_authority_binds_company_task_and_origin() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let parts = RunAuthority::scheduler(company_id, task_id, ExecuteTaskWorkerBody::default())
            .into_parts();

        assert_eq!(parts.company_id, company_id);
        assert_eq!(parts.task_id, task_id);
        assert_eq!(parts.runtime_surface, RuntimeSurface::Console);
        assert!(parts.branch.is_none());
        assert!(parts.subagent.is_none());
        assert!(parts.turn_context.is_none());
    }
}
