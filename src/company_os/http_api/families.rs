//! Product-family routers: the plugin ring of the Company OS HTTP surface.
//!
//! Every family here is a Company OS capability that composes onto the core
//! through routers alone. A family is mounted only when its Cargo feature is on;
//! `full` (the default) mounts all of them, `--no-default-features` is the
//! core-only composition. The core chain in [`super::router`] must never merge a
//! family module directly — `scripts/plugin-ring-contract.test.mjs` pins that,
//! together with the feature list in `Cargo.toml` and the module map in
//! `docs/company-os/PLUGIN_RING.md`.
//!
//! Each family is a pair: the feature-on body merges the family's routers, the
//! feature-off body returns an empty router so the core chain reads the same in
//! both configurations. The modules themselves are still compiled in every
//! configuration until their inbound seams are cut (audit §3.7); this file is
//! the surface gate, not the compile-time one.

use axum::Router;

// Unused in the core-only composition, where every family body below is the
// empty one.
#[allow(unused_imports)]
use crate::company_os as os;
use crate::console::ConsoleState;

/// Governed desktop and browser control (the highest-privilege surface in the binary).
#[cfg(feature = "desktop-control")]
pub(super) fn desktop_control_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::web_run_api::router())
        .merge(os::desktop_control::router())
}

#[cfg(not(feature = "desktop-control"))]
pub(super) fn desktop_control_routes() -> Router<ConsoleState> {
    Router::new()
}

/// OpenAPI-described integrations and the OAuth flows that authorise them.
#[cfg(feature = "openapi-connectors")]
pub(super) fn openapi_connector_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::connector_oauth::router())
        .merge(os::openapi_connector::router())
}

#[cfg(not(feature = "openapi-connectors"))]
pub(super) fn openapi_connector_routes() -> Router<ConsoleState> {
    Router::new()
}

/// WebAuthn passkeys for human approval (sole consumer of `webauthn-rs`).
#[cfg(feature = "passkeys")]
pub(super) fn passkey_routes() -> Router<ConsoleState> {
    Router::new().merge(os::webauthn_api::router())
}

#[cfg(not(feature = "passkeys"))]
pub(super) fn passkey_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Opt-in fleet heartbeat and its collector ingest.
#[cfg(feature = "fleet-telemetry")]
pub(super) fn fleet_telemetry_routes() -> Router<ConsoleState> {
    Router::new().merge(os::fleet_telemetry::router())
}

#[cfg(not(feature = "fleet-telemetry"))]
pub(super) fn fleet_telemetry_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Mailbox control plane and customer intake.
#[cfg(feature = "email-control-plane")]
pub(super) fn email_control_plane_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::email_control_plane::router())
        .merge(os::customer_intake::router())
}

#[cfg(not(feature = "email-control-plane"))]
pub(super) fn email_control_plane_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Beads (`br`/`bv`) outbox and run correlation.
#[cfg(feature = "beads-bridge")]
pub(super) fn beads_bridge_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::bead_correlation::router())
        .merge(os::bead_outbox::router())
}

#[cfg(not(feature = "beads-bridge"))]
pub(super) fn beads_bridge_routes() -> Router<ConsoleState> {
    Router::new()
}

/// External worker adapters, the executor bridge, the chat gateway and trigger delivery.
#[cfg(feature = "external-adapters")]
pub(super) fn external_adapter_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::trigger_delivery::public_webhook_router())
        .merge(os::adapter_protocol::router())
        .merge(os::gateway::router())
        .merge(os::external_adapter::router())
        .merge(os::trigger_delivery::router())
        .merge(os::executor_bridge::router())
}

#[cfg(not(feature = "external-adapters"))]
pub(super) fn external_adapter_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Governed VCS broker surfaces (the broker itself already runs out of process).
#[cfg(feature = "vcs-broker")]
pub(super) fn vcs_broker_routes() -> Router<ConsoleState> {
    Router::new().merge(os::vcs_rewind::router())
}

#[cfg(not(feature = "vcs-broker"))]
pub(super) fn vcs_broker_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Flywheel selection, dynamics, calibration and context.
#[cfg(feature = "flywheel")]
pub(super) fn flywheel_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::flywheel_selector::router())
        .merge(os::flywheel_context::router())
        .merge(os::flywheel_calibration::router())
        .merge(os::flywheel_dynamics::router())
}

#[cfg(not(feature = "flywheel"))]
pub(super) fn flywheel_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Self-improvement loops and every promotion registry they feed.
#[cfg(feature = "self-improvement")]
pub(super) fn self_improvement_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::dsh_adaptation_catalog::router())
        .merge(os::improvement_episodes_http::router())
        .merge(os::decision_curation::router())
        .merge(os::training_datasets::router())
        .merge(os::model_releases::router())
        .merge(os::quality_ratchet::router())
        .merge(os::self_improvement::router())
        .merge(os::store_promotion::router())
        .merge(os::promotion_registry::router())
        .merge(os::trace_skill_promotion::router())
        .merge(os::context_map_promotion::router())
}

#[cfg(not(feature = "self-improvement"))]
pub(super) fn self_improvement_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Review intelligence, artifacts, calibration, maps and readiness.
#[cfg(feature = "review-intelligence")]
pub(super) fn review_intelligence_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::review_artifacts::router())
        .merge(os::review_intelligence::router())
        .merge(os::review_maps::router())
        .merge(os::review_calibration_store::router())
        .merge(os::review_delivery_store::router())
        .merge(os::review_readiness_store::router())
}

#[cfg(not(feature = "review-intelligence"))]
pub(super) fn review_intelligence_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Decision episodes, outcomes, calibration and action bindings.
#[cfg(feature = "decision-calibration")]
pub(super) fn decision_calibration_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::decision_episodes_http::router())
        .merge(os::decision_action_bindings_http::router())
        .merge(os::decision_outcomes_http::router())
        .merge(os::decision_calibration::router())
}

#[cfg(not(feature = "decision-calibration"))]
pub(super) fn decision_calibration_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Scenario Lab, resilience, navigator, workflow economics and outcome radars.
#[cfg(feature = "scenario-lab")]
pub(super) fn scenario_lab_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::scenario_lab::router())
        .merge(os::company_resilience::router())
        .merge(os::outcome_quality::router())
        .merge(os::outcome_radar::router())
        .merge(os::company_navigator::router())
}

#[cfg(not(feature = "scenario-lab"))]
pub(super) fn scenario_lab_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Demos, intelligence signals, radars and dashboards that read the ledger and propose.
#[cfg(feature = "radars")]
pub(super) fn radar_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::operational_health::router())
        .merge(os::investor_demo::router())
        .merge(os::board::router())
        .merge(os::intelligence_operator::router())
        .merge(os::business_data::router())
        .merge(os::enterprise_context::router())
        .merge(os::db_intelligence::router())
        .merge(os::paperclip_parity::router())
        .merge(os::goal_graph::router())
        .merge(os::dead_star::router())
        .merge(os::gepa_service::router())
        .merge(os::intelligence_signals::router())
        .merge(os::sentinel::router())
        .merge(os::ccir_registry::router())
        .merge(os::handoff_brief::router())
        .merge(os::risk_posture::router())
}

#[cfg(not(feature = "radars"))]
pub(super) fn radar_routes() -> Router<ConsoleState> {
    Router::new()
}

/// Alternate execution lanes: RLM REPL, code mode, TTSR, forks, the trace router, HITL scheduling and the validation broker.
#[cfg(feature = "execution-lanes")]
pub(super) fn execution_lane_routes() -> Router<ConsoleState> {
    Router::new()
        .merge(os::validation_broker::router())
        .merge(os::ttsr_runtime::router())
        .merge(os::run_fork_execution::router())
        .merge(os::trace_router::router())
        .merge(os::hitl_scheduler::router())
        .merge(os::rlm_tools_bridge::router())
}

#[cfg(not(feature = "execution-lanes"))]
pub(super) fn execution_lane_routes() -> Router<ConsoleState> {
    Router::new()
}

/// The living world: definitions a company adds by prompting, their checks,
/// human decisions, calls with no model in the loop, and world state.
#[cfg(feature = "living-world")]
pub(super) fn living_world_routes() -> Router<ConsoleState> {
    Router::new().merge(os::world_http::router())
}

#[cfg(not(feature = "living-world"))]
pub(super) fn living_world_routes() -> Router<ConsoleState> {
    Router::new()
}
