//! # hsm-lsp-bridge
//!
//! A read-only Language Server Protocol client for Company OS. It speaks
//! Content-Length framed JSON-RPC 2.0 over a language server's stdio and
//! answers three symbol questions: `textDocument/references`,
//! `textDocument/definition`, and `textDocument/rename` as a preview.
//!
//! ## Guarantees
//!
//! - **Read-only.** A rename returns the server's `WorkspaceEdit` as evidence
//!   and is never applied. A server-initiated `workspace/applyEdit` is
//!   answered `applied: false`.
//! - **Confined.** Requested files must resolve (after symlinks) inside the
//!   session's workspace root, and result locations outside it are dropped
//!   and counted.
//! - **Bounded.** Every operation has a deadline; frames above
//!   [`MAX_FRAME_BYTES`] and headers above [`MAX_HEADER_BYTES`] are refused.
//! - **Fail closed.** Malformed framing, oversized frames, broken pipes and
//!   interrupted writes close the session ([`LspSession::is_closed`]); the
//!   caller should stop the server. A timeout while waiting for a reply keeps
//!   the session, because the reader buffers partial frames and later skips
//!   the stale reply by id.
//!
//! Positions are 0-based LSP line/character pairs, with `character` counted
//! in UTF-16 code units (the protocol default).

mod error;
mod evidence;
mod framing;
mod session;

pub use error::LspBridgeError;
pub use evidence::{
    FileEditEvidence, LocationEvidence, LocationSet, Position, Range, RenamePreview,
    ResourceOperationEvidence, TextEditEvidence, MAX_EXCERPT_CHARS, MAX_LOCATIONS,
    MAX_RENAME_EDITS,
};
pub use framing::{MAX_FRAME_BYTES, MAX_HEADER_BYTES};
pub use session::{LspSession, SymbolQuery, MAX_DOCUMENT_BYTES};
