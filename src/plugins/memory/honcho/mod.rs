//! Legacy local, Honcho-inspired memory experiment for the personal agent.
//!
//! This is not a Plastic Labs Honcho client. Company OS does not use its
//! conclusions as event, approval, task, or governance records.
//!
//! Its historical implementation includes:
//!
//! 1. **Async cross-session user inference** — a background worker reads every session
//!    transcript and continuously builds a psychological profile (communication style,
//!    goals, frustrations, preferences) without the agent explicitly asking.
//!
//! 2. **UserRepresentation / metamemory** — pre-synthesized insight documents about a
//!    specific peer, stored in the `EntitySummary` network of `HybridMemory` and ready
//!    for instant retrieval at session start.
//!
//! 3. **Token-budget-aware context endpoint** — packs messages + conclusions + peer
//!    summaries to fit exactly N tokens, suitable for constrained LLM context windows.
//!
//! 4. **Configurable session visibility** — per-session control of which participants
//!    see which messages, enabling private sub-conversations inside a session.
//!
//! ## Storage layout
//! ```text
//! ~/.hsmii/honcho/
//!   hybrid_memory.json      ← serialized HybridMemory with EntitySummary entries
//!   peers/
//!     <peer_id>.json        ← latest UserRepresentation per peer
//!   sessions/
//!     <session_id>.json     ← SessionVisibility config
//! ```

pub mod context_packer;
pub mod inference_worker;
pub mod session_visibility;
pub mod user_representation;

pub use context_packer::{ContextBudget, PackedContext, PackedContextBuilder};
pub use inference_worker::HonchoInferenceWorker;
pub use session_visibility::{SessionVisibility, VisibilityMatrix};
pub use user_representation::{
    InferredGoal, InferredPreference, InferredTrait, UserRepresentation,
};

/// Legacy integration is opt-in. The canonical Company OS launch does not set
/// this flag or import inferred peer context into its request prefix.
pub fn enabled() -> bool {
    std::env::var("HSM_HONCHO")
        .map(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true"))
        .unwrap_or(false)
}
