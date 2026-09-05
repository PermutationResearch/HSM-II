//! One escalation envelope for every "raise this now" message.
//!
//! Three escalation sites grew three private shapes: the beads-projection
//! failure-streak alarm (threshold 5, its own status vocabulary), the
//! agent-hook consecutive-failure escalation (threshold 2, different field
//! names), and the task SLA escalation job (a third convention). "Push
//! exceptions up, not sideways" only works when *up* speaks one language, so
//! this module is the single `hsm.company_os.escalation.v1` envelope those
//! sites — and any future site — emit.
//!
//! The envelope deliberately carries no free-form category: `source`,
//! `reason`, and `requested_authority` are closed sets, because an open
//! string would let each emitter re-invent its own vocabulary inside the
//! shared shape, which is exactly the drift this type exists to stop. The
//! prose lives in `evidence` — a bounded pointer to where the proof is, not
//! the proof itself.
//!
//! An envelope is a message, not a state: emitting one changes nothing by
//! itself. The site that raises it still owns its own ledger write; the
//! envelope is the payload those writes now share.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Schema identity every serialized envelope carries.
pub const ESCALATION_SCHEMA: &str = "hsm.company_os.escalation.v1";

/// Largest evidence pointer accepted, in bytes. A pointer names where the
/// proof lives (a route, an id, a path); anything longer is the proof being
/// pasted in, which belongs in the ledger the pointer points at.
pub const ESCALATION_EVIDENCE_MAX_BYTES: usize = 512;

/// Largest stable identifier accepted for the scope the escalation concerns.
pub const ESCALATION_SCOPE_ID_MAX_BYTES: usize = 256;

/// Which subsystem is raising. Closed set: a new escalation site earns a
/// variant here, in one reviewable place, instead of a new string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationSource {
    /// The beads projection reconciliation loop (failure-streak alarm).
    BeadsProjectionReconciliation,
    /// Agent-harness tool receipts (consecutive tool-failure streak).
    AgentToolReceipts,
    /// Task SLA deadlines (the `escalate_after` automation job).
    TaskSla,
    /// Subagent spawn settlement (close-contract violations).
    SubagentSettlement,
}

impl EscalationSource {
    /// Stable token for receipts and aggregation.
    pub fn slug(self) -> &'static str {
        match self {
            Self::BeadsProjectionReconciliation => "beads_projection_reconciliation",
            Self::AgentToolReceipts => "agent_tool_receipts",
            Self::TaskSla => "task_sla",
            Self::SubagentSettlement => "subagent_settlement",
        }
    }
}

/// The operational extent the requested authority may act on.
///
/// The identifier travels separately as `scope_id`, keeping this vocabulary
/// closed while still naming the concrete run, task, lane, or company.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationScope {
    Run,
    Task,
    Lane,
    Company,
}

impl EscalationScope {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Task => "task",
            Self::Lane => "lane",
            Self::Company => "company",
        }
    }
}

/// Why the source is escalating. Closed set, shared across all sources, so
/// an operator dashboard can aggregate "streak escalations" without knowing
/// which subsystem raised them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationReason {
    /// N consecutive failures with no intervening success. Requires `streak`.
    ConsecutiveFailureStreak,
    /// A declared deadline elapsed without the work reaching a terminal state.
    SlaDeadlineElapsed,
    /// A subagent's close block declared authority its role does not hold.
    CloseContractViolation,
}

impl EscalationReason {
    /// Stable token for receipts and aggregation.
    pub fn slug(self) -> &'static str {
        match self {
            Self::ConsecutiveFailureStreak => "consecutive_failure_streak",
            Self::SlaDeadlineElapsed => "sla_deadline_elapsed",
            Self::CloseContractViolation => "close_contract_violation",
        }
    }
}

/// What the raiser is asking for. An escalation without a requested authority
/// is a complaint; this field is what makes it a message someone can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestedAuthority {
    /// Surface the evidence for review while work may continue.
    Advise,
    /// Park the scoped work pending an authorized decision.
    Pause,
    /// Stop the scoped work immediately.
    Halt,
}

impl RequestedAuthority {
    /// Stable token for receipts and aggregation.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Advise => "advise",
            Self::Pause => "pause",
            Self::Halt => "halt",
        }
    }
}

/// Why an envelope could not be built. Construction fails closed: a site
/// that cannot state its evidence or its streak has not finished forming
/// the message it wants to send up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscalationRejection {
    /// The scope identifier was empty after trimming.
    EmptyScopeId,
    /// The scope identifier exceeded [`ESCALATION_SCOPE_ID_MAX_BYTES`].
    ScopeIdTooLong { bytes: usize, limit: usize },
    /// The scope identifier contained control characters.
    ScopeIdNotPrintable,
    /// Evidence pointer was empty after trimming.
    EmptyEvidence,
    /// Evidence pointer exceeded [`ESCALATION_EVIDENCE_MAX_BYTES`].
    EvidenceTooLong { bytes: usize, limit: usize },
    /// Evidence pointer contained control characters.
    EvidenceNotPrintable,
    /// A streak-based reason was raised without a streak of at least one.
    MissingStreak,
    /// A streak-based reason was raised without a threshold of at least one.
    MissingThreshold,
    /// The observed streak had not reached the declared threshold.
    StreakBelowThreshold { streak: u64, threshold: u64 },
}

impl std::fmt::Display for EscalationRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyScopeId => write!(f, "escalation scope_id is empty"),
            Self::ScopeIdTooLong { bytes, limit } => {
                write!(f, "escalation scope_id is {bytes} bytes; limit is {limit}")
            }
            Self::ScopeIdNotPrintable => {
                write!(f, "escalation scope_id contains control characters")
            }
            Self::EmptyEvidence => write!(f, "escalation evidence pointer is empty"),
            Self::EvidenceTooLong { bytes, limit } => write!(
                f,
                "escalation evidence pointer is {bytes} bytes; limit is {limit}"
            ),
            Self::EvidenceNotPrintable => {
                write!(f, "escalation evidence pointer contains control characters")
            }
            Self::MissingStreak => write!(
                f,
                "consecutive_failure_streak escalation requires a streak of at least 1"
            ),
            Self::MissingThreshold => write!(
                f,
                "consecutive_failure_streak escalation requires a threshold of at least 1"
            ),
            Self::StreakBelowThreshold { streak, threshold } => write!(
                f,
                "escalation streak {streak} has not reached threshold {threshold}"
            ),
        }
    }
}

/// The shared escalation message.
///
/// `streak` is optional because only streak-based reasons have one; the
/// constructor enforces that a streak reason carries it and others may not
/// invent one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EscalationEnvelope {
    pub source: EscalationSource,
    pub scope: EscalationScope,
    pub scope_id: String,
    pub reason: EscalationReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streak: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u64>,
    /// Bounded pointer to where the proof lives: a route, ledger id, or path.
    pub evidence: String,
    pub requested_authority: RequestedAuthority,
}

impl EscalationEnvelope {
    /// Builds an envelope, refusing malformed messages rather than storing
    /// them.
    pub fn new(
        source: EscalationSource,
        scope: EscalationScope,
        scope_id: &str,
        reason: EscalationReason,
        streak: Option<u64>,
        threshold: Option<u64>,
        evidence: &str,
        requested_authority: RequestedAuthority,
    ) -> Result<Self, EscalationRejection> {
        let scope_id = scope_id.trim();
        if scope_id.is_empty() {
            return Err(EscalationRejection::EmptyScopeId);
        }
        if scope_id.len() > ESCALATION_SCOPE_ID_MAX_BYTES {
            return Err(EscalationRejection::ScopeIdTooLong {
                bytes: scope_id.len(),
                limit: ESCALATION_SCOPE_ID_MAX_BYTES,
            });
        }
        if scope_id.chars().any(char::is_control) {
            return Err(EscalationRejection::ScopeIdNotPrintable);
        }
        let evidence = evidence.trim();
        if evidence.is_empty() {
            return Err(EscalationRejection::EmptyEvidence);
        }
        if evidence.len() > ESCALATION_EVIDENCE_MAX_BYTES {
            return Err(EscalationRejection::EvidenceTooLong {
                bytes: evidence.len(),
                limit: ESCALATION_EVIDENCE_MAX_BYTES,
            });
        }
        if evidence.chars().any(char::is_control) {
            return Err(EscalationRejection::EvidenceNotPrintable);
        }
        let (streak, threshold) = match (reason, streak, threshold) {
            (EscalationReason::ConsecutiveFailureStreak, Some(streak), _) if streak < 1 => {
                return Err(EscalationRejection::MissingStreak);
            }
            (EscalationReason::ConsecutiveFailureStreak, _, Some(threshold)) if threshold < 1 => {
                return Err(EscalationRejection::MissingThreshold);
            }
            (EscalationReason::ConsecutiveFailureStreak, Some(streak), Some(threshold))
                if streak < threshold =>
            {
                return Err(EscalationRejection::StreakBelowThreshold { streak, threshold });
            }
            (EscalationReason::ConsecutiveFailureStreak, Some(streak), Some(threshold)) => {
                (Some(streak), Some(threshold))
            }
            (EscalationReason::ConsecutiveFailureStreak, None, _) => {
                return Err(EscalationRejection::MissingStreak);
            }
            (EscalationReason::ConsecutiveFailureStreak, _, None) => {
                return Err(EscalationRejection::MissingThreshold);
            }
            // A non-streak reason carries no streak even when the caller
            // offers one: the field means "the streak that triggered this",
            // not "a number that was nearby".
            (_, _, _) => (None, None),
        };
        Ok(Self {
            source,
            scope,
            scope_id: scope_id.to_string(),
            reason,
            streak,
            threshold,
            evidence: evidence.to_string(),
            requested_authority,
        })
    }

    /// The envelope as a ledger payload, schema identity included.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "schema": ESCALATION_SCHEMA,
            "source": self.source.slug(),
            "scope": self.scope.slug(),
            "scope_id": self.scope_id,
            "reason": self.reason.slug(),
            "evidence": self.evidence,
            "requested_authority": self.requested_authority.slug(),
        });
        if let Some(streak) = self.streak {
            value["streak"] = json!(streak);
        }
        if let Some(threshold) = self.threshold {
            value["threshold"] = json!(threshold);
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_reason_requires_observation_and_threshold() {
        let missing = EscalationEnvelope::new(
            EscalationSource::AgentToolReceipts,
            EscalationScope::Company,
            "company-x",
            EscalationReason::ConsecutiveFailureStreak,
            None,
            Some(2),
            "governance_event:receipt-x",
            RequestedAuthority::Advise,
        );
        assert_eq!(missing.unwrap_err(), EscalationRejection::MissingStreak);
        let zero = EscalationEnvelope::new(
            EscalationSource::AgentToolReceipts,
            EscalationScope::Company,
            "company-x",
            EscalationReason::ConsecutiveFailureStreak,
            Some(0),
            Some(2),
            "governance_event:receipt-x",
            RequestedAuthority::Advise,
        );
        assert_eq!(zero.unwrap_err(), EscalationRejection::MissingStreak);
        let missing_threshold = EscalationEnvelope::new(
            EscalationSource::AgentToolReceipts,
            EscalationScope::Company,
            "company-x",
            EscalationReason::ConsecutiveFailureStreak,
            Some(2),
            None,
            "governance_event:receipt-x",
            RequestedAuthority::Advise,
        );
        assert_eq!(
            missing_threshold.unwrap_err(),
            EscalationRejection::MissingThreshold
        );
        let below = EscalationEnvelope::new(
            EscalationSource::AgentToolReceipts,
            EscalationScope::Company,
            "company-x",
            EscalationReason::ConsecutiveFailureStreak,
            Some(1),
            Some(2),
            "governance_event:receipt-x",
            RequestedAuthority::Advise,
        );
        assert_eq!(
            below.unwrap_err(),
            EscalationRejection::StreakBelowThreshold {
                streak: 1,
                threshold: 2
            }
        );
    }

    #[test]
    fn non_streak_reason_drops_an_offered_streak() {
        let envelope = EscalationEnvelope::new(
            EscalationSource::TaskSla,
            EscalationScope::Task,
            "0b291d1c",
            EscalationReason::SlaDeadlineElapsed,
            Some(7),
            Some(3),
            "task:0b291d1c",
            RequestedAuthority::Pause,
        )
        .unwrap();
        assert_eq!(envelope.streak, None);
        assert_eq!(envelope.threshold, None);
        assert!(envelope.to_json().get("streak").is_none());
        assert!(envelope.to_json().get("threshold").is_none());
    }

    #[test]
    fn evidence_is_bounded_and_printable() {
        let build = |evidence: &str| {
            EscalationEnvelope::new(
                EscalationSource::BeadsProjectionReconciliation,
                EscalationScope::Company,
                "company-x",
                EscalationReason::ConsecutiveFailureStreak,
                Some(5),
                Some(5),
                evidence,
                RequestedAuthority::Advise,
            )
        };
        assert_eq!(build("  ").unwrap_err(), EscalationRejection::EmptyEvidence);
        assert_eq!(
            build("a\nb").unwrap_err(),
            EscalationRejection::EvidenceNotPrintable
        );
        let long = "x".repeat(ESCALATION_EVIDENCE_MAX_BYTES + 1);
        assert!(matches!(
            build(&long).unwrap_err(),
            EscalationRejection::EvidenceTooLong { .. }
        ));
    }

    #[test]
    fn json_shape_is_stable() {
        let envelope = EscalationEnvelope::new(
            EscalationSource::BeadsProjectionReconciliation,
            EscalationScope::Company,
            "company-123",
            EscalationReason::ConsecutiveFailureStreak,
            Some(5),
            Some(5),
            "projection_reconciliation_event:event-456",
            RequestedAuthority::Advise,
        )
        .unwrap();
        let value = envelope.to_json();
        assert_eq!(value["schema"], ESCALATION_SCHEMA);
        assert_eq!(value["source"], "beads_projection_reconciliation");
        assert_eq!(value["scope"], "company");
        assert_eq!(value["scope_id"], "company-123");
        assert_eq!(value["reason"], "consecutive_failure_streak");
        assert_eq!(value["streak"], 5);
        assert_eq!(value["threshold"], 5);
        assert_eq!(
            value["evidence"],
            "projection_reconciliation_event:event-456"
        );
        assert_eq!(value["requested_authority"], "advise");
    }

    #[test]
    fn serde_round_trip_rejects_unknown_fields() {
        let envelope = EscalationEnvelope::new(
            EscalationSource::SubagentSettlement,
            EscalationScope::Lane,
            "subagent_settlement",
            EscalationReason::CloseContractViolation,
            None,
            None,
            "spawn:9d1f",
            RequestedAuthority::Advise,
        )
        .unwrap();
        let serialized = serde_json::to_value(&envelope).unwrap();
        let decoded: EscalationEnvelope = serde_json::from_value(serialized).unwrap();
        assert_eq!(decoded, envelope);
        let forged = json!({
            "source": "task_sla",
            "scope": "task",
            "scope_id": "x",
            "reason": "sla_deadline_elapsed",
            "evidence": "task:x",
            "requested_authority": "pause",
            "invented_field": true,
        });
        assert!(serde_json::from_value::<EscalationEnvelope>(forged).is_err());
    }
}
