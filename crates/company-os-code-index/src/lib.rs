//! Local code search for agents.
//!
//! One SQLite file holds every indexed checkout. It stores hashes, paths, line
//! ranges, vectors and contentless word indexes, never source lines: results
//! are read back from disk and dropped when the file has changed since it was
//! indexed. Plan: `docs/plans/2026-12-22-local-agent-coding-stack.md`.

pub mod chunk;
pub mod embed;
pub mod grep;
pub mod mcp;
pub mod merkle;
pub mod search;
pub mod store;
pub mod sync;

use sha2::{Digest, Sha256};

/// Lowercase hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}
