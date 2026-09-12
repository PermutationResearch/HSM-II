//! Semantic marker inventory and compaction-quality scorer.
//!
//! The implementation lives in `hsm-agent-context::semantic_quality`, next to
//! the compaction manager it gates, so the crate-level compaction bench and
//! the agent-stack gate binding use exactly the scorer the LCM lane uses.
//! This module re-exports it under the historical path.

pub use hsm_agent_context::semantic_quality::*;
