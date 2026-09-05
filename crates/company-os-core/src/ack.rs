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

//! ## What is NOT an ack rung
//!
//! Three vocabularies in this repo share the words `executing` and
//! `acknowledged` without sharing the meaning, and conflating them would be
//! the same mistake as leaving the ladder untyped. A grep for the bare words
//! will hit all of them; only the first belongs here.
//!
//! - **Workflow phases** (`created`, `planning`, `executing`,
//!   `awaiting_human`, `reviewing`, `complete`, `failed`) in
//!   `company_os::workflow_state::TRANSITIONS`, and the ledger transitions
//!   driven from `tools::company_os_tools`. A phase describes where the WORK
//!   is; a rung describes how far an INSTRUCTION got. A workflow can sit in
//!   `executing` across many instructions, each with its own rung.
//! - **Delivery acknowledgement** (`AnnotationDelivery::Acknowledged` in
//!   `company_os::review_annotation_store`) is already its own closed enum:
//!   a human confirming receipt of a review annotation, not an executor
//!   committing to an instruction.
//! - **External wire fields**, notably the A2A adapter's `{"received": true}`
//!   response key. That key is a protocol contract with outside clients and
//!   is frozen; the ladder rung travels alongside it in a separate field.
//!
//! Adding a rung-shaped word to one of those vocabularies does not make it a
//! rung. If a new site genuinely reports how far an instruction got, it uses
//! this enum.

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

    /// The bead's acceptance drive (hsm-doctrine-ack-ladder-1aam): one
    /// instruction walked the whole positive spine, and one refused partway
    /// with a reason code. The pairwise tests above check the lattice; this
    /// checks that a caller can actually *drive* an instruction through it,
    /// which is the property the ladder exists to give.
    #[test]
    fn a_command_drives_the_full_ladder_and_a_refusal_stops_it() {
        // received -> understood -> will_execute -> executing -> executed
        let spine = [
            AckLevel::Received,
            AckLevel::Understood,
            AckLevel::WillExecute,
            AckLevel::Executing,
            AckLevel::Executed,
        ];
        let mut current = spine[0];
        for next in spine.into_iter().skip(1) {
            assert!(
                current.advances_to(next),
                "{} must advance to {}",
                current.slug(),
                next.slug()
            );
            current = next;
        }
        assert_eq!(current, AckLevel::Executed);
        assert!(current.is_terminal(), "executed ends the ladder");
        assert!(
            !current.advances_to(AckLevel::Executing),
            "a finished instruction cannot re-enter the ladder"
        );

        // received -> cannot_execute, carrying the reason the caller acts on.
        // The rung says the instruction is definitively not running; the
        // reason code says why, and the two travel together.
        let refused = AckLevel::Received;
        assert!(refused.advances_to(AckLevel::CannotExecute));
        let terminal = AckLevel::CannotExecute;
        let receipt = serde_json::json!({
            "ack": terminal,
            "reason_code": "human_approval_required",
        });
        assert_eq!(receipt["ack"], serde_json::json!("cannot_execute"));
        assert_eq!(receipt["reason_code"], "human_approval_required");
        assert!(terminal.is_terminal());
        assert!(
            !terminal.advances_to(AckLevel::Executing),
            "a refusal is an answer, not a pause"
        );
    }

    #[test]
    fn serde_uses_the_slugs() {
        let value = serde_json::to_value(AckLevel::WillExecute).unwrap();
        assert_eq!(value, serde_json::json!("will_execute"));
        let parsed: AckLevel = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, AckLevel::WillExecute);
    }
}
