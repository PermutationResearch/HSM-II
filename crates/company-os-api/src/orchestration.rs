//! Surface-neutral worker-run orchestration.

use crate::worker_events::{
    FrameIdentity, SequencedFrame, StreamError, StreamValidator, TerminalOutcome,
};
use crate::worker_lane::WorkerLane;

/// Company OS lifecycle state for a single worker attempt.
///
/// Concrete HTTP/WebSocket handlers and worker drivers feed frames into this
/// state machine; sequencing and terminal semantics remain owned by the API
/// layer rather than by any transport implementation.
pub struct WorkerRunOrchestrator {
    lane: WorkerLane,
    timeout_secs: u64,
    validator: StreamValidator,
}

impl WorkerRunOrchestrator {
    pub fn new(identity: FrameIdentity, lane: WorkerLane) -> Self {
        Self {
            lane,
            timeout_secs: company_os_core::runtime_policy::operator_worker_timeout_secs(),
            validator: StreamValidator::new(identity),
        }
    }

    pub fn lane(&self) -> WorkerLane {
        self.lane
    }

    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs
    }

    pub fn negotiate(offered_major: u32) -> Result<(), StreamError> {
        StreamValidator::negotiate(offered_major)
    }

    pub fn accept(&mut self, frame: SequencedFrame) -> Result<(), StreamError> {
        self.validator.accept(frame)
    }

    pub fn finish(&self) -> Result<TerminalOutcome, StreamError> {
        self.validator.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_events::{WorkerFrame, WORKER_PROTOCOL_MAJOR};
    use uuid::Uuid;

    fn identity() -> FrameIdentity {
        FrameIdentity {
            company_id: Uuid::from_u128(1),
            task_id: Some(Uuid::from_u128(2)),
            run_id: Uuid::from_u128(3),
            attempt_id: Uuid::from_u128(4),
        }
    }

    fn frame(identity: &FrameIdentity, sequence: u64, frame: WorkerFrame) -> SequencedFrame {
        SequencedFrame {
            identity: identity.clone(),
            sequence,
            frame,
        }
    }

    #[test]
    fn owns_lane_policy_and_terminal_orchestration() {
        let id = identity();
        let mut run = WorkerRunOrchestrator::new(id.clone(), WorkerLane::Lite);
        assert_eq!(run.lane(), WorkerLane::Lite);
        assert!((60..=3600).contains(&run.timeout_secs()));
        WorkerRunOrchestrator::negotiate(WORKER_PROTOCOL_MAJOR).unwrap();
        run.accept(frame(&id, 0, WorkerFrame::RunStart {})).unwrap();
        run.accept(frame(
            &id,
            1,
            WorkerFrame::Terminal {
                outcome: TerminalOutcome::Succeeded,
                detail: None,
            },
        ))
        .unwrap();
        assert_eq!(run.finish(), Ok(TerminalOutcome::Succeeded));
    }
}
