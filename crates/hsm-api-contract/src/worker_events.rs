//! Unified worker event protocol (runtime program Phase D, Task 13).
//!
//! Normalizes worker lifecycle, streaming deltas, tool traffic, and terminal
//! outcomes into typed frames with company/task/run/attempt identity, a
//! monotonic sequence with gap/conflicting-duplicate rejection, and exactly one
//! terminal event per run attempt. Clean-room HSM design.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Protocol major version; negotiation rejects mismatched majors.
pub const WORKER_PROTOCOL_MAJOR: u32 = 1;

/// Event names callers may not submit through the generic event-append API.
/// This is deliberately additive; it does not certify other historical names.
pub fn is_host_only_execution_event(event_type: &str) -> bool {
    [
        "coding_worker_prompt_supplied",
        "coding_worker_usage",
        "tool_result_landed",
        "tool_result_delivery_claimed",
        "tool_result_delivery_acknowledged",
        "workspace_baseline_admitted",
        "workspace_baseline_tool_start",
        "workspace_baseline_tool_complete",
        "workspace_baseline_terminal",
        "macos_runtime_integration_admitted",
        "macos_runtime_integration_tool_start",
        "macos_runtime_integration_tool_complete",
        "macos_runtime_integration_terminal",
    ]
    .iter()
    .any(|reserved| event_type.trim().eq_ignore_ascii_case(reserved))
}

#[cfg(test)]
#[test]
fn baseline_receipts_are_reserved_from_caller_event_append() {
    for event in [
        "workspace_baseline_admitted",
        "workspace_baseline_tool_start",
        "workspace_baseline_tool_complete",
        "workspace_baseline_terminal",
    ] {
        assert!(is_host_only_execution_event(event), "unreserved {event}");
        assert!(is_host_only_execution_event(&format!(
            " {} ",
            event.to_uppercase()
        )));
    }
    assert!(!is_host_only_execution_event("operator_note"));
}

#[cfg(test)]
#[test]
fn macos_runtime_integration_receipts_are_reserved_from_caller_event_append() {
    for event in [
        "macos_runtime_integration_admitted",
        "macos_runtime_integration_tool_start",
        "macos_runtime_integration_tool_complete",
        "macos_runtime_integration_terminal",
    ] {
        assert!(
            is_host_only_execution_event(event),
            "unreserved integration event {event}"
        );
        assert!(is_host_only_execution_event(&format!(
            " {} ",
            event.to_uppercase()
        )));
    }
    assert!(!is_host_only_execution_event("macos_operator_note"));
}

/// Identity carried on every frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameIdentity {
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Uuid,
    pub attempt_id: Uuid,
}

/// Host-authored observation, not a worker grant or proof of model attention.
/// The runtime may persist this only after successful manifest transmission
/// and verification of the worker's one-time-token handshake.
#[derive(Clone, Debug, Serialize)]
pub struct WorkerPromptDeliveryReceipt {
    pub schema: &'static str,
    pub identity: FrameIdentity,
    pub prompt_digest: String,
    pub prompt_bytes: usize,
    pub stage: &'static str,
    pub boundary: &'static str,
    pub acknowledgement: &'static str,
    pub model_consumption: &'static str,
}

impl WorkerPromptDeliveryReceipt {
    pub fn after_verified_handshake(identity: FrameIdentity, prompt: &str) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            schema: "hsm.company_os.worker_prompt_delivery.v1",
            identity,
            prompt_digest: format!("sha256:{:x}", Sha256::digest(prompt.as_bytes())),
            prompt_bytes: prompt.len(),
            stage: "manifest_written_handshake_verified",
            boundary: "subprocess_stdin",
            acknowledgement: "run_token_only",
            model_consumption: "not_attested",
        }
    }
}

/// Terminal outcome of a run attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalOutcome {
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

/// Typed worker frames. Internally tagged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerFrame {
    Hello {
        protocol_major: u32,
        capabilities: Vec<String>,
    },
    RunStart {},
    RunAccepted {},
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    /// Provider-owned observation of the model that actually handled the
    /// turn.  This is advisory only until the Company OS host compares it to
    /// the immutable admission binding; a contradiction is a hard run
    /// failure, never a silent provider substitution.
    ModelObserved {
        model: String,
    },
    /// Complete token usage for one provider turn, deduplicated by usage_id.
    /// Cost, when reported, is cumulative for the CLI run; never sum snapshots.
    Usage {
        usage_id: String,
        input_tokens: u64,
        cached_input_tokens: Option<u64>,
        output_tokens: u64,
        cost_usd: Option<f64>,
        source: String,
    },
    ToolInputDelta {
        tool_call_id: String,
        partial_json: String,
    },
    ToolRequest {
        tool_call_id: String,
        tool_name: String,
        /// Complete final arguments — partial deltas never authorize execution.
        arguments: serde_json::Value,
    },
    ToolResult {
        tool_call_id: String,
        status: String,
        output: serde_json::Value,
    },
    Compaction {
        summary_ref: String,
    },
    /// Operator guidance injected into a run that is already executing.
    ///
    /// Host → worker only. It rides the same stdio channel as tool results
    /// because a contained worker has no inbound network path, and it is
    /// carried on the host's independent outbound sequence, so it never
    /// perturbs the worker's inbound numbering.
    Steer {
        text: String,
    },
    Cancel {},
    Cancelled {},
    Heartbeat {},
    Ack {
        acked_sequence: u64,
    },
    Terminal {
        outcome: TerminalOutcome,
        detail: Option<String>,
    },
}

/// A sequenced frame on the wire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequencedFrame {
    pub identity: FrameIdentity,
    pub sequence: u64,
    pub frame: WorkerFrame,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    InvalidUsage {
        sequence: u64,
    },
    ProtocolMajorMismatch {
        offered: u32,
    },
    SequenceGap {
        expected: u64,
        got: u64,
    },
    ConflictingDuplicate {
        sequence: u64,
    },
    IdentityMismatch {
        sequence: u64,
    },
    AfterTerminal {
        sequence: u64,
    },
    /// Stream ended (EOF) without a terminal frame — failure, never success.
    EofBeforeTerminal,
    DuplicateTerminal {
        sequence: u64,
    },
}

/// Validates an ordered frame stream for one run attempt.
pub struct StreamValidator {
    identity: FrameIdentity,
    next_sequence: u64,
    seen: Vec<SequencedFrame>,
    terminal_seen: bool,
}

impl StreamValidator {
    pub fn new(identity: FrameIdentity) -> Self {
        Self {
            identity,
            next_sequence: 0,
            seen: Vec::new(),
            terminal_seen: false,
        }
    }

    /// Negotiate the protocol: same major or reject.
    pub fn negotiate(offered_major: u32) -> Result<(), StreamError> {
        if offered_major == WORKER_PROTOCOL_MAJOR {
            Ok(())
        } else {
            Err(StreamError::ProtocolMajorMismatch {
                offered: offered_major,
            })
        }
    }

    /// Accept the next frame. Exact retransmits of an already-accepted frame
    /// are idempotent; conflicting duplicates and gaps are rejected.
    pub fn accept(&mut self, frame: SequencedFrame) -> Result<(), StreamError> {
        if frame.identity != self.identity {
            return Err(StreamError::IdentityMismatch {
                sequence: frame.sequence,
            });
        }
        if frame.sequence < self.next_sequence {
            let prior = &self.seen[frame.sequence as usize];
            return if *prior == frame {
                Ok(()) // exact retransmit
            } else {
                Err(StreamError::ConflictingDuplicate {
                    sequence: frame.sequence,
                })
            };
        }
        if frame.sequence > self.next_sequence {
            return Err(StreamError::SequenceGap {
                expected: self.next_sequence,
                got: frame.sequence,
            });
        }
        if self.terminal_seen {
            return Err(if matches!(frame.frame, WorkerFrame::Terminal { .. }) {
                StreamError::DuplicateTerminal {
                    sequence: frame.sequence,
                }
            } else {
                StreamError::AfterTerminal {
                    sequence: frame.sequence,
                }
            });
        }
        if let WorkerFrame::Usage {
            usage_id,
            input_tokens,
            cached_input_tokens,
            output_tokens,
            cost_usd,
            source,
        } = &frame.frame
        {
            const MAX_EXACT_INTEGER: u64 = 9_007_199_254_740_991;
            let invalid = usage_id.trim().is_empty()
                || usage_id.len() > 256
                || source != "provider_reported"
                || input_tokens
                    .checked_add(*output_tokens)
                    .is_none_or(|total| total > MAX_EXACT_INTEGER)
                || cached_input_tokens.is_some_and(|cached| cached > *input_tokens)
                || cost_usd.is_some_and(|cost| !cost.is_finite() || cost < 0.0)
                || self.seen.iter().any(|prior| {
                    matches!(&prior.frame,
                    WorkerFrame::Usage { usage_id: prior_id, .. } if prior_id == usage_id)
                        && prior.frame != frame.frame
                });
            if invalid {
                return Err(StreamError::InvalidUsage {
                    sequence: frame.sequence,
                });
            }
        }
        if matches!(frame.frame, WorkerFrame::Terminal { .. }) {
            self.terminal_seen = true;
        }
        self.next_sequence = frame.sequence + 1;
        self.seen.push(frame);
        Ok(())
    }

    /// Close the stream: EOF without a terminal frame is a failure.
    pub fn finish(&self) -> Result<TerminalOutcome, StreamError> {
        self.seen
            .iter()
            .find_map(|f| match &f.frame {
                WorkerFrame::Terminal { outcome, .. } => Some(*outcome),
                _ => None,
            })
            .ok_or(StreamError::EofBeforeTerminal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_usage_is_validated_and_cannot_conflict_across_sequences() {
        let value = serde_json::json!({"type":"usage", "usage_id":"turn-1",
            "input_tokens":120, "cached_input_tokens":80, "output_tokens":12,
            "cost_usd":null, "source":"provider_reported"});
        let usage: WorkerFrame =
            serde_json::from_value(value.clone()).expect("typed provider usage");
        let mut validator = StreamValidator::new(identity());
        validator.accept(frame(0, usage.clone())).unwrap();
        validator
            .accept(frame(1, usage))
            .expect("identical usage observation is idempotent");
        let mut changed = value;
        changed["output_tokens"] = serde_json::json!(13);
        assert!(
            validator
                .accept(frame(2, serde_json::from_value(changed).unwrap()))
                .is_err(),
            "a usage identity cannot acquire contradictory accounting"
        );
    }

    fn identity() -> FrameIdentity {
        FrameIdentity {
            company_id: Uuid::from_u128(1),
            task_id: None,
            run_id: Uuid::from_u128(2),
            attempt_id: Uuid::from_u128(3),
        }
    }

    fn frame(seq: u64, frame: WorkerFrame) -> SequencedFrame {
        SequencedFrame {
            identity: identity(),
            sequence: seq,
            frame,
        }
    }

    #[test]
    fn negotiation_rejects_wrong_major() {
        assert!(StreamValidator::negotiate(WORKER_PROTOCOL_MAJOR).is_ok());
        assert_eq!(
            StreamValidator::negotiate(99),
            Err(StreamError::ProtocolMajorMismatch { offered: 99 })
        );
    }

    #[test]
    fn ordered_stream_with_single_terminal_finishes() {
        let mut v = StreamValidator::new(identity());
        v.accept(frame(0, WorkerFrame::RunStart {})).unwrap();
        v.accept(frame(1, WorkerFrame::TextDelta { text: "hi".into() }))
            .unwrap();
        v.accept(frame(
            2,
            WorkerFrame::Terminal {
                outcome: TerminalOutcome::Succeeded,
                detail: None,
            },
        ))
        .unwrap();
        assert_eq!(v.finish(), Ok(TerminalOutcome::Succeeded));
    }

    #[test]
    fn gaps_and_conflicting_duplicates_are_rejected_but_retransmits_ok() {
        let mut v = StreamValidator::new(identity());
        let f0 = frame(0, WorkerFrame::RunStart {});
        v.accept(f0.clone()).unwrap();
        assert_eq!(
            v.accept(frame(2, WorkerFrame::Heartbeat {})),
            Err(StreamError::SequenceGap {
                expected: 1,
                got: 2
            })
        );
        // Exact retransmit is idempotent.
        v.accept(f0).unwrap();
        // Conflicting duplicate is rejected.
        assert_eq!(
            v.accept(frame(0, WorkerFrame::Heartbeat {})),
            Err(StreamError::ConflictingDuplicate { sequence: 0 })
        );
    }

    #[test]
    fn eof_before_terminal_is_failure_and_terminal_is_unique() {
        let mut v = StreamValidator::new(identity());
        v.accept(frame(0, WorkerFrame::RunStart {})).unwrap();
        assert_eq!(v.finish(), Err(StreamError::EofBeforeTerminal));
        v.accept(frame(
            1,
            WorkerFrame::Terminal {
                outcome: TerminalOutcome::Failed,
                detail: None,
            },
        ))
        .unwrap();
        assert_eq!(
            v.accept(frame(
                2,
                WorkerFrame::Terminal {
                    outcome: TerminalOutcome::Succeeded,
                    detail: None
                }
            )),
            Err(StreamError::DuplicateTerminal { sequence: 2 })
        );
    }

    #[test]
    fn identity_mismatch_is_rejected() {
        let mut v = StreamValidator::new(identity());
        let mut wrong = frame(0, WorkerFrame::RunStart {});
        wrong.identity.run_id = Uuid::from_u128(99);
        assert_eq!(
            v.accept(wrong),
            Err(StreamError::IdentityMismatch { sequence: 0 })
        );
    }

    #[test]
    fn frames_serialize_round_trip() {
        let f = frame(
            0,
            WorkerFrame::ModelObserved {
                model: "claude-opus-5".into(),
            },
        );
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<SequencedFrame>(&json).unwrap(), f);
    }
}
