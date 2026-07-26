//! Versioned, model-facing Company OS command/query protocol.
//!
//! Models interact with this contract, never with SQL, Beads, or module-shaped
//! product internals. The server remains responsible for authentication,
//! admission, authorization, idempotency, and cross-store reconciliation.

mod validation;
mod wire;

pub use wire::*;

#[cfg(test)]
mod tests;
