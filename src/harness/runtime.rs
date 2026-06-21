//! Minimal harness runtime: turn-scoped transitions + optional JSONL sink.

use std::io;
use std::path::PathBuf;
use std::time::Instant;

use super::events::{HarnessEvent, TransitionParams};
use super::store::HarnessStore;
use super::types::{HarnessState, TaskOutcome};

struct EmitStep {
    turn_index: usize,
    from_state: HarnessState,
    to_state: HarnessState,
    duration_ms: Option<u64>,
    outcome: Option<TaskOutcome>,
    detail: Option<String>,
}

pub struct HarnessRuntime {
    pub trace_id: String,
    pub agent_id: String,
    pub runner_name: String,
    store: Option<HarnessStore>,
}

impl HarnessRuntime {
    /// No-op runtime (no file I/O).
    pub fn noop() -> Self {
        Self {
            trace_id: String::new(),
            agent_id: "eval".to_string(),
            runner_name: "noop".to_string(),
            store: None,
        }
    }

    /// Build from env:
    /// - `HSM_HARNESS_LOG` — JSONL log path (if unset, runtime is noop).
    /// - `HSM_HARNESS_TRACE_ID` — optional trace id (default: random uuid).
    /// - `HSM_HARNESS_AGENT_ID` — optional agent id (default: `eval`).
    /// - `HSM_HARNESS_CHECKPOINT_DIR` — optional checkpoint directory.
    pub fn from_env(runner_name: impl Into<String>) -> io::Result<Self> {
        let runner_name = runner_name.into();
        match std::env::var("HSM_HARNESS_LOG") {
            Ok(log_path) => {
                let trace_id = std::env::var("HSM_HARNESS_TRACE_ID")
                    .unwrap_or_else(|_| uuid::Uuid::new_v4().to_string());
                let agent_id =
                    std::env::var("HSM_HARNESS_AGENT_ID").unwrap_or_else(|_| "eval".to_string());
                let checkpoint_dir = std::env::var("HSM_HARNESS_CHECKPOINT_DIR")
                    .ok()
                    .map(PathBuf::from);
                let store = HarnessStore::new(PathBuf::from(log_path), checkpoint_dir)?;
                Ok(Self {
                    trace_id,
                    agent_id,
                    runner_name,
                    store: Some(store),
                })
            }
            Err(_) => Ok(Self {
                trace_id: String::new(),
                agent_id: "eval".to_string(),
                runner_name,
                store: None,
            }),
        }
    }

    fn emit(&mut self, task_id: &str, step: EmitStep) {
        let Some(ref store) = self.store else {
            return;
        };
        let ev = HarnessEvent::transition(TransitionParams {
            trace_id: self.trace_id.clone(),
            agent_id: self.agent_id.clone(),
            runner_name: self.runner_name.clone(),
            task_id: task_id.to_string(),
            turn_index: step.turn_index,
            from_state: step.from_state,
            to_state: step.to_state,
            duration_ms: step.duration_ms,
            outcome: step.outcome,
            detail: step.detail,
        });
        if let Err(e) = store.append_event(&ev) {
            tracing::warn!(target: "harness", "harness append_event failed: {}", e);
        }
    }

    /// Mark start of an eval turn: `Queued -> Running`.
    pub fn turn_begin(&mut self, task_id: &str, turn_index: usize) {
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Queued,
                to_state: HarnessState::Running,
                duration_ms: None,
                outcome: None,
                detail: None,
            },
        );
    }

    /// Mark waiting for tool execution: `Running -> WaitingTool`.
    pub fn waiting_tool(&mut self, task_id: &str, turn_index: usize, tool_name: &str) {
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Running,
                to_state: HarnessState::WaitingTool,
                duration_ms: None,
                outcome: None,
                detail: Some(format!("tool={}", tool_name)),
            },
        );
    }

    /// Mark paused (e.g., HITL approval): `Running -> Paused`.
    pub fn paused(&mut self, task_id: &str, turn_index: usize, reason: &str) {
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Running,
                to_state: HarnessState::Paused,
                duration_ms: None,
                outcome: None,
                detail: Some(reason.to_string()),
            },
        );
    }

    /// Mark resumed from pause: `Paused -> Resumed -> Running`.
    pub fn resumed(&mut self, task_id: &str, turn_index: usize) {
        // Emit Resumed first
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Paused,
                to_state: HarnessState::Resumed,
                duration_ms: None,
                outcome: None,
                detail: None,
            },
        );
        // Then transition to Running
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Resumed,
                to_state: HarnessState::Running,
                duration_ms: None,
                outcome: None,
                detail: None,
            },
        );
    }

    /// Mark end of turn after work finished.
    pub fn turn_end(
        &mut self,
        task_id: &str,
        turn_index: usize,
        step_start: Instant,
        error: Option<&str>,
    ) {
        let duration_ms = step_start.elapsed().as_millis() as u64;
        let (to, outcome, detail) = if error.is_none() {
            (HarnessState::Completed, Some(TaskOutcome::Success), None)
        } else {
            (
                HarnessState::Failed,
                Some(TaskOutcome::Error),
                error.map(|s| s.lines().next().unwrap_or(s).to_string()),
            )
        };
        self.emit(
            task_id,
            EmitStep {
                turn_index,
                from_state: HarnessState::Running,
                to_state: to,
                duration_ms: Some(duration_ms),
                outcome,
                detail,
            },
        );
    }
}
