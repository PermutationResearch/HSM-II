//! Persisted tool-cycle checkpoints and transient resume (Task 12).
//!
//! After a provider/network failure, an agent loop must resume WITHOUT
//! replaying completed side effects. This module defines the checkpoint
//! journal — each boundary persisted separately — and the resume planner that
//! decides, per tool call, whether to reuse a completed result, re-execute a
//! safe in-flight claim, or stop for human reconciliation on an ambiguous
//! provider or destructive-tool outcome.
//!
//! Contract highlights (clean-room from HSM requirements):
//! * idempotency keys are stable per (session, turn) and are REUSED on retry;
//! * a completed tool result is never removed or re-executed;
//! * a stream EOF without a provider finish marker is incomplete, not success;
//! * after process loss, a provider start without a durable terminal result is
//!   externally ambiguous until an idempotency/retrieval-capable broker proves
//!   otherwise, so it must reconcile rather than blindly retry;
//! * every resume emits a receipt describing what was decided and why.

use serde::{Deserialize, Serialize};

/// Stable idempotency key for one provider request cycle.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CycleKey {
    pub session_id: String,
    pub turn: u64,
}

impl CycleKey {
    pub fn as_idempotency_key(&self) -> String {
        format!("{}:{}", self.session_id, self.turn)
    }
}

/// The only provider recovery capabilities that a broker may attest for one
/// outbound operation. Capability is stored in the private journal and must
/// come from trusted provider configuration, never a model/tool argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRecoveryCapability {
    /// The provider cannot prove the outcome of a request after a crash.
    /// Recovery must stop for reconciliation.
    ReconcileOnly,
    /// The provider broker can submit the exact private idempotency key and
    /// retrieve or deduplicate the original operation's accepted result.
    IdempotencyAndRetrieval,
}

/// Provider-operation decision for a recovered cycle. This is deliberately
/// separate from tool-call decisions: outbound provider work is a distributed
/// side effect and cannot be inferred from local start/finish markers alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ProviderResumeDecision {
    /// No provider operation was journaled for this cycle.
    NoOperation,
    /// Reconstruct the agent loop from this encrypted accepted response.
    ReplayAcceptedResponse { operation_id: String },
    /// Ask the trusted broker to retrieve/deduplicate this exact operation.
    /// Only `IdempotencyAndRetrieval` can produce this decision.
    RetrieveOrRetry { operation_id: String },
    /// The external outcome cannot be safely inferred or recovered.
    RequiresReconciliation,
}

/// One persisted checkpoint record. Each boundary is journaled separately so
/// a crash between any two leaves an unambiguous record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckpointRecord {
    /// The user's turn content was persisted.
    UserTurn { key: CycleKey },
    /// The assistant requested a tool call (complete final arguments).
    AssistantToolCall {
        key: CycleKey,
        call_id: String,
        tool_name: String,
        arguments: serde_json::Value,
    },
    /// Execution of a tool call was claimed (about to run).
    ToolClaim {
        key: CycleKey,
        call_id: String,
        /// Whether the tool can mutate external state.
        destructive: bool,
    },
    /// A tool call finished; the result is durable.
    ToolResult {
        key: CycleKey,
        call_id: String,
        tool_name: String,
        status: String,
        duration_ms: u64,
        output: serde_json::Value,
    },
    /// A provider request was started for this cycle.
    ProviderRequestStart { key: CycleKey },
    /// A trusted provider broker persisted a private dispatch intent before it
    /// crossed the provider boundary. The opaque operation ID, idempotency
    /// key, and exact retry payload are encrypted; only a capability confirmed
    /// by broker configuration can ever authorize retrieval/retry after a
    /// crash. `recovery_payload` is deliberately opaque to the resume planner:
    /// a certified transport must understand it and must reuse the exact bytes
    /// when its documented recovery protocol requires re-submission.
    ProviderDispatchIntent {
        key: CycleKey,
        operation_id: String,
        provider_idempotency_key: String,
        #[serde(default)]
        recovery_payload: String,
        recovery_capability: ProviderRecoveryCapability,
    },
    /// An explicit-terminal provider response accepted by the broker. The
    /// complete response is encrypted so recovery can replay it without a
    /// second provider request.
    ProviderAcceptedResponse {
        key: CycleKey,
        operation_id: String,
        response: String,
    },
    /// One bounded private receipt for a recovered provider operation. The
    /// public projection contains only its action; session idempotency and all
    /// counts remain encrypted with the record.
    ProviderResumeReceipt {
        key: CycleKey,
        receipt: ResumeReceipt,
        provider_decision: ProviderResumeDecision,
    },
    /// The provider stream reported its explicit finish marker.
    ProviderFinish { key: CycleKey },
}

impl CheckpointRecord {
    pub fn key(&self) -> &CycleKey {
        match self {
            Self::UserTurn { key }
            | Self::AssistantToolCall { key, .. }
            | Self::ToolClaim { key, .. }
            | Self::ToolResult { key, .. }
            | Self::ProviderRequestStart { key }
            | Self::ProviderDispatchIntent { key, .. }
            | Self::ProviderAcceptedResponse { key, .. }
            | Self::ProviderResumeReceipt { key, .. }
            | Self::ProviderFinish { key } => key,
        }
    }
}

/// Per-tool-call resume decision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CallDecision {
    /// A durable result exists: return it verbatim; never re-execute.
    ReuseCompletedResult { call_id: String },
    /// Claimed but unfinished, tool is non-destructive: safe to re-execute
    /// under the same idempotency key.
    ReExecuteSafe { call_id: String },
    /// Claimed but unfinished AND destructive: ambiguous — a human or a
    /// reconciliation job must decide. Resume must not proceed past this.
    RequiresReconciliation { call_id: String },
    /// Requested by the assistant but never claimed: execute normally.
    ExecuteFresh { call_id: String },
}

/// Whole-cycle resume plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResumePlan {
    pub key: CycleKey,
    pub idempotency_key: String,
    pub calls: Vec<CallDecision>,
    /// True only when a provider broker has proven that this exact request can
    /// be retried. A raw provider-start marker alone never establishes that
    /// proof: the process could die after remote completion but before it
    /// persisted the response.
    pub retry_provider_request: bool,
    /// A durable provider start without a finish is an ambiguous external
    /// outcome. Do not issue another request unless a provider broker can
    /// retrieve/deduplicate the original request under the same key.
    pub provider_reconciliation_required: bool,
    /// Exact provider-operation handling for a recovered cycle.
    pub provider_decision: ProviderResumeDecision,
    /// True when any call requires reconciliation; execution must pause.
    pub blocked_on_reconciliation: bool,
}

/// Receipt emitted for every resume, describing the decisions taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeReceipt {
    pub schema: String,
    pub idempotency_key: String,
    pub reused_results: usize,
    pub reexecuted_safe: usize,
    pub fresh_executions: usize,
    pub reconciliations_required: usize,
    pub provider_request_retried: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResumeError {
    /// Records from a different cycle were mixed into the journal slice.
    MixedCycleKeys,
    /// A result exists for a call that was never requested — journal corrupt.
    ResultWithoutRequest { call_id: String },
    /// An accepted provider response did not match a trusted private dispatch
    /// intent, so it cannot be replayed.
    ProviderResponseWithoutIntent { operation_id: String },
    /// A provider intent is malformed and cannot be sent to a broker.
    InvalidProviderOperation { reason: String },
}

fn valid_provider_operation_id(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn valid_provider_idempotency_key(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_provider_recovery_payload(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512_000
}

/// Compute the resume plan for one cycle from its journal, in append order.
pub fn plan_resume(
    key: &CycleKey,
    journal: &[CheckpointRecord],
) -> Result<ResumePlan, ResumeError> {
    if journal.iter().any(|r| r.key() != key) {
        return Err(ResumeError::MixedCycleKeys);
    }

    let requested: Vec<&str> = journal
        .iter()
        .filter_map(|r| match r {
            CheckpointRecord::AssistantToolCall { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let claimed: Vec<(&str, bool)> = journal
        .iter()
        .filter_map(|r| match r {
            CheckpointRecord::ToolClaim {
                call_id,
                destructive,
                ..
            } => Some((call_id.as_str(), *destructive)),
            _ => None,
        })
        .collect();
    let completed: Vec<&str> = journal
        .iter()
        .filter_map(|r| match r {
            CheckpointRecord::ToolResult { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();

    for call_id in &completed {
        if !requested.contains(call_id) {
            return Err(ResumeError::ResultWithoutRequest {
                call_id: call_id.to_string(),
            });
        }
    }

    let mut calls = Vec::new();
    let mut blocked = false;
    for call_id in &requested {
        let decision = if completed.contains(call_id) {
            CallDecision::ReuseCompletedResult {
                call_id: call_id.to_string(),
            }
        } else if let Some((_, destructive)) = claimed.iter().find(|(id, _)| id == call_id) {
            if *destructive {
                blocked = true;
                CallDecision::RequiresReconciliation {
                    call_id: call_id.to_string(),
                }
            } else {
                CallDecision::ReExecuteSafe {
                    call_id: call_id.to_string(),
                }
            }
        } else {
            CallDecision::ExecuteFresh {
                call_id: call_id.to_string(),
            }
        };
        calls.push(decision);
    }

    let provider_intents = journal
        .iter()
        .filter_map(|record| match record {
            CheckpointRecord::ProviderDispatchIntent {
                operation_id,
                provider_idempotency_key,
                recovery_payload,
                recovery_capability,
                ..
            } => Some((
                operation_id.as_str(),
                provider_idempotency_key.as_str(),
                recovery_payload.as_str(),
                *recovery_capability,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    for (operation_id, idempotency_key, recovery_payload, _) in &provider_intents {
        if !valid_provider_operation_id(operation_id)
            || !valid_provider_idempotency_key(idempotency_key)
            || (!recovery_payload.is_empty() && !valid_provider_recovery_payload(recovery_payload))
        {
            return Err(ResumeError::InvalidProviderOperation {
                reason:
                    "provider dispatch intent has an invalid opaque operation, idempotency key, or recovery payload"
                        .to_string(),
            });
        }
    }
    let provider_responses = journal
        .iter()
        .filter_map(|record| match record {
            CheckpointRecord::ProviderAcceptedResponse {
                operation_id,
                response,
                ..
            } => Some((operation_id.as_str(), response.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    for (operation_id, response) in &provider_responses {
        if !valid_provider_operation_id(operation_id)
            || response.is_empty()
            || response.len() > 512_000
        {
            return Err(ResumeError::InvalidProviderOperation {
                reason: "provider accepted response has invalid operation identity or size"
                    .to_string(),
            });
        }
        if !provider_intents
            .iter()
            .any(|(intent_id, _, _, _)| intent_id == operation_id)
        {
            return Err(ResumeError::ProviderResponseWithoutIntent {
                operation_id: operation_id.to_string(),
            });
        }
    }
    let legacy_started = journal
        .iter()
        .any(|r| matches!(r, CheckpointRecord::ProviderRequestStart { .. }));
    let legacy_finished = journal
        .iter()
        .any(|r| matches!(r, CheckpointRecord::ProviderFinish { .. }));
    let provider_decision =
        if let Some((operation_id, _, recovery_payload, capability)) = provider_intents.last() {
            if provider_responses
                .iter()
                .any(|(response_id, _)| response_id == operation_id)
            {
                ProviderResumeDecision::ReplayAcceptedResponse {
                    operation_id: (*operation_id).to_string(),
                }
            } else if *capability == ProviderRecoveryCapability::IdempotencyAndRetrieval
                && valid_provider_recovery_payload(recovery_payload)
            {
                ProviderResumeDecision::RetrieveOrRetry {
                    operation_id: (*operation_id).to_string(),
                }
            } else {
                ProviderResumeDecision::RequiresReconciliation
            }
        } else if legacy_started || legacy_finished {
            // Legacy start/finish rows never carried an accepted encrypted response
            // nor a broker capability. A process may have died at any boundary.
            ProviderResumeDecision::RequiresReconciliation
        } else {
            ProviderResumeDecision::NoOperation
        };
    let provider_reconciliation_required = matches!(
        provider_decision,
        ProviderResumeDecision::RequiresReconciliation
    );
    let retry_provider_request = matches!(
        provider_decision,
        ProviderResumeDecision::RetrieveOrRetry { .. }
    );

    Ok(ResumePlan {
        key: key.clone(),
        idempotency_key: key.as_idempotency_key(),
        calls,
        retry_provider_request,
        provider_reconciliation_required,
        provider_decision,
        blocked_on_reconciliation: blocked || provider_reconciliation_required,
    })
}

/// Build the receipt for an executed resume plan.
pub fn resume_receipt(plan: &ResumePlan) -> ResumeReceipt {
    let count = |f: fn(&CallDecision) -> bool| plan.calls.iter().filter(|c| f(c)).count();
    ResumeReceipt {
        schema: "company_os.tool_cycle_resume_receipt.v1".to_string(),
        idempotency_key: plan.idempotency_key.clone(),
        reused_results: count(|c| matches!(c, CallDecision::ReuseCompletedResult { .. })),
        reexecuted_safe: count(|c| matches!(c, CallDecision::ReExecuteSafe { .. })),
        fresh_executions: count(|c| matches!(c, CallDecision::ExecuteFresh { .. })),
        reconciliations_required: count(|c| {
            matches!(c, CallDecision::RequiresReconciliation { .. })
        }) + usize::from(plan.provider_reconciliation_required),
        provider_request_retried: plan.retry_provider_request,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key() -> CycleKey {
        CycleKey {
            session_id: "sess-1".into(),
            turn: 7,
        }
    }

    fn call(call_id: &str) -> CheckpointRecord {
        CheckpointRecord::AssistantToolCall {
            key: key(),
            call_id: call_id.into(),
            tool_name: "bash".into(),
            arguments: json!({"cmd": "ls"}),
        }
    }

    fn claim(call_id: &str, destructive: bool) -> CheckpointRecord {
        CheckpointRecord::ToolClaim {
            key: key(),
            call_id: call_id.into(),
            destructive,
        }
    }

    fn result(call_id: &str) -> CheckpointRecord {
        CheckpointRecord::ToolResult {
            key: key(),
            call_id: call_id.into(),
            tool_name: "bash".into(),
            status: "ok".into(),
            duration_ms: 12,
            output: json!("done"),
        }
    }

    fn provider_intent(capability: ProviderRecoveryCapability) -> CheckpointRecord {
        CheckpointRecord::ProviderDispatchIntent {
            key: key(),
            operation_id: "provider-op-7".into(),
            provider_idempotency_key: "private-provider-key-7".into(),
            recovery_payload: "exact private provider request".into(),
            recovery_capability: capability,
        }
    }

    fn accepted_provider_response() -> CheckpointRecord {
        CheckpointRecord::ProviderAcceptedResponse {
            key: key(),
            operation_id: "provider-op-7".into(),
            response: "accepted provider response".into(),
        }
    }

    #[test]
    fn completed_results_are_reused_never_reexecuted() {
        let journal = vec![
            CheckpointRecord::UserTurn { key: key() },
            call("c1"),
            claim("c1", true),
            result("c1"),
            CheckpointRecord::ProviderRequestStart { key: key() },
        ];
        let plan = plan_resume(&key(), &journal).unwrap();
        assert_eq!(
            plan.calls,
            vec![CallDecision::ReuseCompletedResult {
                call_id: "c1".into()
            }]
        );
        // Completed destructive call does not itself block, but an unmatched
        // provider start is externally ambiguous after process loss.
        assert!(plan.blocked_on_reconciliation);
        assert!(plan.provider_reconciliation_required);
        assert!(
            !plan.retry_provider_request,
            "raw provider starts must not be blindly retried"
        );
        assert_eq!(plan.idempotency_key, "sess-1:7", "stable key is reused");
    }

    #[test]
    fn unfinished_destructive_claim_requires_reconciliation_and_blocks() {
        let journal = vec![call("c1"), claim("c1", true)];
        let plan = plan_resume(&key(), &journal).unwrap();
        assert_eq!(
            plan.calls,
            vec![CallDecision::RequiresReconciliation {
                call_id: "c1".into()
            }]
        );
        assert!(plan.blocked_on_reconciliation);
        assert!(
            !plan.retry_provider_request,
            "no provider retry while reconciliation is pending"
        );
    }

    #[test]
    fn unfinished_safe_claim_reexecutes_and_unclaimed_executes_fresh() {
        let journal = vec![call("c1"), call("c2"), claim("c1", false)];
        let plan = plan_resume(&key(), &journal).unwrap();
        assert_eq!(
            plan.calls,
            vec![
                CallDecision::ReExecuteSafe {
                    call_id: "c1".into()
                },
                CallDecision::ExecuteFresh {
                    call_id: "c2".into()
                },
            ]
        );
    }

    #[test]
    fn eof_without_finish_marker_requires_provider_reconciliation_not_success() {
        let started_only = vec![CheckpointRecord::ProviderRequestStart { key: key() }];
        let plan = plan_resume(&key(), &started_only).unwrap();
        assert!(!plan.retry_provider_request, "EOF must not blindly retry");
        assert!(plan.provider_reconciliation_required);
        assert!(plan.blocked_on_reconciliation);

        let legacy_finished = vec![
            CheckpointRecord::ProviderRequestStart { key: key() },
            CheckpointRecord::ProviderFinish { key: key() },
        ];
        let legacy_plan = plan_resume(&key(), &legacy_finished).unwrap();
        assert!(
            legacy_plan.provider_reconciliation_required,
            "legacy finish lacks an encrypted accepted response and cannot replay safely"
        );

        let broker_finished = vec![
            provider_intent(ProviderRecoveryCapability::ReconcileOnly),
            accepted_provider_response(),
            CheckpointRecord::ProviderFinish { key: key() },
        ];
        let broker_plan = plan_resume(&key(), &broker_finished).unwrap();
        assert!(!broker_plan.retry_provider_request);
        assert!(!broker_plan.provider_reconciliation_required);
        assert!(!broker_plan.blocked_on_reconciliation);
    }

    #[test]
    fn only_attested_provider_broker_can_retrieve_or_retry_after_crash() {
        let reconciling = plan_resume(
            &key(),
            &[provider_intent(ProviderRecoveryCapability::ReconcileOnly)],
        )
        .expect("valid reconcile-only provider intent");
        assert_eq!(
            reconciling.provider_decision,
            ProviderResumeDecision::RequiresReconciliation
        );
        assert!(reconciling.provider_reconciliation_required);
        assert!(!reconciling.retry_provider_request);

        let retrievable = plan_resume(
            &key(),
            &[provider_intent(
                ProviderRecoveryCapability::IdempotencyAndRetrieval,
            )],
        )
        .expect("valid retrievable provider intent");
        assert_eq!(
            retrievable.provider_decision,
            ProviderResumeDecision::RetrieveOrRetry {
                operation_id: "provider-op-7".into(),
            }
        );
        assert!(!retrievable.provider_reconciliation_required);
        assert!(retrievable.retry_provider_request);
    }

    #[test]
    fn encrypted_accepted_response_replays_without_another_provider_request() {
        let plan = plan_resume(
            &key(),
            &[
                provider_intent(ProviderRecoveryCapability::ReconcileOnly),
                accepted_provider_response(),
            ],
        )
        .expect("accepted response is bound to its intent");
        assert_eq!(
            plan.provider_decision,
            ProviderResumeDecision::ReplayAcceptedResponse {
                operation_id: "provider-op-7".into(),
            }
        );
        assert!(!plan.provider_reconciliation_required);
        assert!(!plan.retry_provider_request);
    }

    #[test]
    fn provider_response_without_intent_or_malformed_keys_fail_closed() {
        assert_eq!(
            plan_resume(&key(), &[accepted_provider_response()]),
            Err(ResumeError::ProviderResponseWithoutIntent {
                operation_id: "provider-op-7".into(),
            })
        );
        let malformed = CheckpointRecord::ProviderDispatchIntent {
            key: key(),
            operation_id: "not valid/operation".into(),
            provider_idempotency_key: "private-provider-key-7".into(),
            recovery_payload: "exact private provider request".into(),
            recovery_capability: ProviderRecoveryCapability::IdempotencyAndRetrieval,
        };
        assert!(matches!(
            plan_resume(&key(), &[malformed]),
            Err(ResumeError::InvalidProviderOperation { .. })
        ));
        let oversized_payload = CheckpointRecord::ProviderDispatchIntent {
            key: key(),
            operation_id: "provider-op-7".into(),
            provider_idempotency_key: "private-provider-key-7".into(),
            recovery_payload: "x".repeat(512_001),
            recovery_capability: ProviderRecoveryCapability::ReconcileOnly,
        };
        assert!(matches!(
            plan_resume(&key(), &[oversized_payload]),
            Err(ResumeError::InvalidProviderOperation { .. })
        ));
    }

    #[test]
    fn legacy_capable_intent_without_exact_retry_payload_requires_reconciliation() {
        let mut encoded = serde_json::to_value(provider_intent(
            ProviderRecoveryCapability::IdempotencyAndRetrieval,
        ))
        .expect("serialize current encrypted record shape");
        // A pre-payload encrypted row carries the prior JSON shape. The
        // default preserves decryptability but never creates retry authority.
        encoded
            .as_object_mut()
            .expect("record is an object")
            .remove("recovery_payload");
        let legacy: CheckpointRecord =
            serde_json::from_value(encoded).expect("deserialize legacy record shape");
        let plan = plan_resume(&key(), &[legacy]).expect("old intent is safely understood");
        assert_eq!(
            plan.provider_decision,
            ProviderResumeDecision::RequiresReconciliation
        );
        assert!(!plan.retry_provider_request);
        assert!(plan.provider_reconciliation_required);
    }

    #[test]
    fn journal_corruption_is_rejected() {
        // Result for a call never requested.
        let orphan = vec![result("ghost")];
        assert_eq!(
            plan_resume(&key(), &orphan),
            Err(ResumeError::ResultWithoutRequest {
                call_id: "ghost".into()
            })
        );
        // Mixed cycle keys.
        let foreign = CheckpointRecord::UserTurn {
            key: CycleKey {
                session_id: "other".into(),
                turn: 1,
            },
        };
        assert_eq!(
            plan_resume(&key(), &[foreign]),
            Err(ResumeError::MixedCycleKeys)
        );
    }

    #[test]
    fn resume_receipt_summarizes_decisions() {
        let journal = vec![
            call("c1"),
            claim("c1", true),
            result("c1"),
            call("c2"),
            claim("c2", false),
            call("c3"),
            CheckpointRecord::ProviderRequestStart { key: key() },
        ];
        let plan = plan_resume(&key(), &journal).unwrap();
        let receipt = resume_receipt(&plan);
        assert_eq!(receipt.reused_results, 1);
        assert_eq!(receipt.reexecuted_safe, 1);
        assert_eq!(receipt.fresh_executions, 1);
        assert_eq!(receipt.reconciliations_required, 1);
        assert!(!receipt.provider_request_retried);
        assert_eq!(receipt.idempotency_key, "sess-1:7");
    }
}
