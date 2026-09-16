//! Company OS HTTP contracts and worker orchestration.
//!
//! The root crate supplies concrete HTTP state, worker drivers, and product
//! adapters. This crate owns the surface-neutral request/response protocol and
//! worker lifecycle state machine above [`company_os_core`].

pub mod control_plane;
pub mod decision_episodes;
pub mod http;
pub mod improvement_episodes;
pub mod operator;
pub mod orchestration;
pub mod tasks;
pub mod worker_events;
pub mod worker_lane;
pub mod workflow_selector;

pub use company_os_core as core;
pub use company_os_core::pack;
pub use tasks::*;
