//! # hsm-hashline
//!
//! Collision-safe hashline editing — the protocol core of bead `hsm-io9`,
//! first-party clean-room from the HSM acceptance criteria (not a nanocodex
//! port).
//!
//! A model reads a bounded versioned [`Snapshot`] — line numbers plus short
//! adaptive hash anchors — and emits only changed content as anchored
//! [`EditOp`]s. [`apply_edit`] revalidates the full authority chain before
//! producing bytes: normalized path, full domain-separated file digest,
//! workspace generation, lease fence, and every referenced anchor. Any
//! failure rejects the whole request with no partial mutation.
//!
//! What the anchors are NOT: authority. Short prefixes are prompt-efficient
//! locators; a matching prefix on a stale file proves nothing, which is why
//! the digest/generation/fence checks run first and unconditionally.
//!
//! ## Boundary
//!
//! This crate is pure — no I/O, no Postgres, no lease acquisition. It
//! complements, never replaces, the VCS broker and Company OS file leases:
//! the governed integration (bead `hsm-agent-file-leases-vnz`, currently
//! blocked on the `hsm-native-vcs-git-jj-m0z` security gate) supplies real
//! `generation`/`fence` values, reopens files through the governed workspace
//! boundary, publishes atomically, and authors governance receipts from
//! [`ChangedFileProof`]. Nothing here is wired to live agent tools until
//! those gates close.

mod edit;
mod snapshot;

pub use edit::{
    apply_edit, AnchorRef, ApplyOutcome, ChangedFileProof, EditOp, EditPolicy, EditRequest,
};
pub use snapshot::{
    file_digest, line_hash, take_snapshot, validate_path, LineAnchor, NewlineKind, Snapshot,
    SnapshotPolicy,
};

/// Every way a snapshot or edit can fail. All rejections are total; none
/// leave partial mutations.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HashlineError {
    #[error("invalid path {path:?}: {reason}")]
    InvalidPath { path: String, reason: String },
    #[error("file is not valid UTF-8 at byte offset {offset}")]
    InvalidUtf8 { offset: usize },
    #[error("{what} ({actual}) exceeds limit ({limit})")]
    TooLarge {
        what: &'static str,
        actual: usize,
        limit: usize,
    },
    #[error("stale snapshot: expected file digest {expected}, current is {actual}")]
    StaleSnapshot { expected: String, actual: String },
    #[error("workspace generation drift: request expects {expected}, current is {actual}")]
    GenerationDrift { expected: u64, actual: u64 },
    #[error("lease fence mismatch")]
    FenceMismatch,
    #[error("edit request has no operations")]
    EmptyRequest,
    #[error("anchor references line {line} which does not exist: {reason}")]
    MissingAnchor { line: u32, reason: String },
    #[error("anchor at line {line} does not match: {reason}")]
    AnchorMismatch { line: u32, reason: String },
    #[error("inverted range: start line {start} is after end line {end}")]
    InvertedRange { start: u32, end: u32 },
    #[error("overlapping operations: {first} and {second}")]
    OverlappingOps { first: String, second: String },
    #[error("inserted line contains a newline character")]
    NewlineInInsertedLine,
    #[error("insert operation with no lines")]
    EmptyInsert,
}
