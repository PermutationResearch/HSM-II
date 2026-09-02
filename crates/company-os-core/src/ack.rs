//! The acknowledgement ladder: one typed vocabulary for "how far has this
//! instruction actually gotten".
//!
//! Boolean success collapses five different facts into one bit. The ladder
//! keeps them apart: an instruction is *received* (it arrived), *understood*
//! (it parsed and was admitted), *will-execute* (the executor committed to
//! it), *executing* (work observably started), *executed* (it finished), or
//! *cannot-execute* (a definitive refusal or failure — also an answer, not
//! an absence of one).
//!
//! The words `executing`, `executed`, and `acknowledged` already appear as
//! unrelated string literals across several modules with no shared type;
//! this module is where they become one vocabulary. The five-loop lesson
//! applies verbatim: `Executing` means work started, and **only** that — it
//! must never be read as "supervised", "healthy", or "will finish". A rung
//! is a fact about the past, never a promise about the future.
//!
//! Legacy vocabularies map in through explicit, documented conversions
//! rather than blanket `From` impls, because each mapping is a semantic
//! claim someone must be able to review — and where a legacy status has no
//! honest rung (an outcome pending reconciliation), the conversion says so
//! with `None` instead of guessing.

use serde::{Deserialize, Serialize};

/// One rung of the acknowledgement ladder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckLevel {
    /// The instruction arrived. Nothing is known about whether it parsed.
    Received,
    /// The instruction parsed and passed admission. Nothing has committed
    /// to running it.
    Understood,
    /// An executor has durably committed to running the instruction.
    WillExecute,
    /// Work observably started. Started, not supervised: this rung carries
    /// no liveness guarantee and must be paired with its own expiry.
    Executing,
    /// The instruction finished.
    Executed,
    /// The instruction will definitively not be executed: refused, failed
    /// terminally, or cancelled. A terminal answer, not a missing one.
    CannotExecute,
}

impl AckLevel {
    /// Stable token for receipts, projections, and aggregation.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Understood => "understood",
            Self::WillExecute => "will_execute",
            Self::Executing => "executing",
            Self::Executed => "executed",
            Self::CannotExecute => "cannot_execute",
        }
    }

    /// Parses a slug produced by [`AckLevel::slug`].
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "received" => Some(Self::Received),
            "understood" => Some(Self::Understood),
            "will_execute" => Some(Self::WillExecute),
            "executing" => Some(Self::Executing),
            "executed" => Some(Self::Executed),
            "cannot_execute" => Some(Self::CannotExecute),
            _ => None,
        }
    }

    /// Position on the positive spine. `CannotExecute` shares the terminal
    /// position with `Executed`: both end the ladder, in opposite moods.
    fn rank(self) -> u8 {
        match self {
            Self::Received => 0,
            Self::Understood => 1,
            Self::WillExecute => 2,
            Self::Executing => 3,
            Self::Executed | Self::CannotExecute => 4,
        }
    }

    /// Whether no further rung can follow.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Executed | Self::CannotExecute)
    }

    /// Whether reporting `next` after `self` is a coherent progression.
    ///
    /// Forward moves up the spine are valid (skipping rungs is allowed —
    /// a receipt may be the first ack anyone sends), `CannotExecute` is
    /// reachable from any non-terminal rung, and nothing leaves a terminal
    /// rung. Repeating the current rung is a no-op, not a regression.
    pub fn advances_to(self, next: Self) -> bool {
        if self.is_terminal() {
            return false;
        }
        if next == Self::CannotExecute {
            return true;
        }
        next.rank() >= self.rank()
    }

    /// The ladder rung honestly described by a bead-outbox operation
    /// status, or `None` where the status has no rung.
    ///
    /// `reconciliation_required` maps to `None` deliberately: the outcome
    /// is unknown until reconciliation runs, and both `Executed` and
    /// `CannotExecute` would be lies. An unknown outcome is reported as
    /// unknown, never rounded to the nearest rung.
    pub fn from_outbox_status(status: &str) -> Option<Self> {
        match status {
            "prepared" => Some(Self::WillExecute),
            "executing" => Some(Self::Executing),
            "applied" => Some(Self::Executed),
            "refused" => Some(Self::CannotExecute),
            _ => None,
        }
    }

    /// The ladder rung described by an agent-hook receipt outcome.
    ///
    /// The hook protocol admits exactly two outcomes; anything else is a
    /// protocol violation the caller has already rejected.
    pub fn from_hook_outcome(outcome: &str) -> Option<Self> {
        match outcome {
            "success" => Some(Self::Executed),
            "failure" => Some(Self::CannotExecute),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_round_trip() {
        for level in [
            AckLevel::Received,
            AckLevel::Understood,
            AckLevel::WillExecute,
            AckLevel::Executing,
            AckLevel::Executed,
            AckLevel::CannotExecute,
        ] {
            assert_eq!(AckLevel::parse(level.slug()), Some(level));
        }
        assert_eq!(AckLevel::parse("acknowledged"), None);
    }

    #[test]
    fn terminal_rungs_admit_no_successor() {
        assert!(!AckLevel::Executed.advances_to(AckLevel::Executed));
        assert!(!AckLevel::CannotExecute.advances_to(AckLevel::Received));
        assert!(!AckLevel::Executed.advances_to(AckLevel::CannotExecute));
    }

    #[test]
    fn cannot_execute_is_reachable_from_any_live_rung() {
        for level in [
            AckLevel::Received,
            AckLevel::Understood,
            AckLevel::WillExecute,
            AckLevel::Executing,
        ] {
            assert!(level.advances_to(AckLevel::CannotExecute));
        }
    }

    #[test]
    fn the_spine_moves_forward_only() {
        assert!(AckLevel::Received.advances_to(AckLevel::Executed));
        assert!(AckLevel::Understood.advances_to(AckLevel::Executing));
        assert!(!AckLevel::Executing.advances_to(AckLevel::Understood));
        // Repeating the current rung is a no-op, not a regression.
        assert!(AckLevel::Executing.advances_to(AckLevel::Executing));
    }

    #[test]
    fn outbox_mapping_refuses_to_guess_reconciliation() {
        assert_eq!(
            AckLevel::from_outbox_status("prepared"),
            Some(AckLevel::WillExecute)
        );
        assert_eq!(
            AckLevel::from_outbox_status("executing"),
            Some(AckLevel::Executing)
        );
        assert_eq!(
            AckLevel::from_outbox_status("applied"),
            Some(AckLevel::Executed)
        );
        assert_eq!(
            AckLevel::from_outbox_status("refused"),
            Some(AckLevel::CannotExecute)
        );
        assert_eq!(
            AckLevel::from_outbox_status("reconciliation_required"),
            None
        );
        assert_eq!(AckLevel::from_outbox_status("invented"), None);
    }

    #[test]
    fn hook_outcomes_map_to_the_terminal_rungs() {
        assert_eq!(
            AckLevel::from_hook_outcome("success"),
            Some(AckLevel::Executed)
        );
        assert_eq!(
            AckLevel::from_hook_outcome("failure"),
            Some(AckLevel::CannotExecute)
        );
        assert_eq!(AckLevel::from_hook_outcome("partial"), None);
    }

    #[test]
    fn serde_uses_the_slugs() {
        let value = serde_json::to_value(AckLevel::WillExecute).unwrap();
        assert_eq!(value, serde_json::json!("will_execute"));
        let parsed: AckLevel = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, AckLevel::WillExecute);
    }
}
