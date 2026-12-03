//! Small, synchronous evidence storage and deterministic founder-belief replay.
//!
//! Embed [`Ledger`] directly. The CLI and optional HTTP adapter call this same
//! API; the library requires no agent runtime, network, or background threads.

mod error;
#[cfg(feature = "ingest")]
pub mod ingest;
#[cfg(feature = "integrations")]
pub mod integrations;
mod ledger;
mod model;
mod projection;

pub use error::{Error, Result};
pub use ledger::Ledger;
pub use model::{CommercialItem, Event, HistoryItem, Record, Scope, VERSION};

/// Current UTC time in the log's canonical microsecond RFC3339 format.
pub fn timestamp_now() -> String {
    model::utc_text(model::now())
}
