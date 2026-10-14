//! Compatibility path for the reusable agent resume contract.
//!
//! Company OS owns durable storage, tenant authority, and receipts, while the
//! surface-neutral checkpoint vocabulary and deterministic recovery planner
//! live in `hsm-agent-runtime`. Keeping this re-export lets existing product
//! adapters migrate without retaining a second implementation.

pub use hsm_agent_runtime::resume::*;
