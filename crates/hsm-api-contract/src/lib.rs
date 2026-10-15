//! Shared request/response types for Company OS REST endpoints.
//!
//! # Why this crate exists
//!
//! Before this crate, every internal caller of the Company OS HTTP surface
//! (the `hsm_daemon` binary, the agent-chat servers, future SDKs, internal
//! scripts) hand-rolled its own `serde_json::json!({…})` payloads. That meant
//! a typo in a field name would compile fine and only manifest at runtime as
//! silently-dropped data — exactly what bit the daemon's `stigmergic-note`
//! (`note` vs `text`), `checkout` (`ttl_minutes` vs `ttl_sec`), and `release`
//! (`agent_ref` vs `actor`) calls in the May 2026 audit.
//!
//! Both the handler (in `hyper-stigmergy::company_os`) and every caller
//! deserialize/serialize through the **same** struct defined here. A typo now
//! fails the build, not production.
//!
//! # Scope
//!
//! Start small: only the endpoints that have been observed to drift in
//! practice. As more callers are added, move the next-most-touched endpoint's
//! types here.

pub mod company_op;
pub mod contract_pack;
pub mod control_plane;
pub mod executable_plan;
pub mod extension;
pub mod extension_policy;
pub mod extension_provider_resolution;
pub mod gateway;
pub mod optimization;
pub mod pack;
pub mod prepared_knowledge;
pub mod surface;
pub mod tasks;

pub use company_op::*;
pub use contract_pack::*;
pub use control_plane::*;
pub use executable_plan::*;
pub use extension::*;
pub use extension_provider_resolution::*;
pub use gateway::{Attachment, Message, Platform};
pub use hsm_core::{
    Agent, AgentId, Belief, BeliefSource, CompanyId, Drives, Experience, ExperienceOutcome, Role,
    TaskState,
};
pub use optimization::*;
pub use pack::*;
pub use tasks::*;

pub mod worker_events;
pub mod workspace_effect;

pub use workspace_effect::*;

pub mod world_repair;
