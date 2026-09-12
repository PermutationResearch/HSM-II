//! Agent-stack compaction gate bound to the LCM semantic-quality scorer.
//!
//! The binding lives in `hsm-agent-context` (`LcmCompactionGate`) together
//! with the scorer it wraps; this module keeps the historical path.

pub use hsm_agent_context::LcmCompactionGate;
