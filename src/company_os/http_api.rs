use super::*;

mod families;

// Compatibility exports keep focused routes on `http_api::*` while ownership moves to new seams.
pub(crate) use super::http_companies::{
    bootstrap_company_skills, build_llm_vision_alignment_addon, derive_issue_key_prefix,
};
#[cfg(test)]
pub(crate) use super::http_ops::PRINCIPAL_COMPANY_HEADER;
pub(crate) use super::http_ops::{
    emit_task_event, enforce_runtime_budget_stop, lock_mutation_authority_tx,
    require_company_api_auth, require_company_mutation_admission,
    require_human_approval_principal_tx, revalidate_mutation_admission_tx,
    VerifiedMutationAdmission, HUMAN_APPROVAL_SCOPE,
};
pub use super::http_ops::{
    start_automation_worker, start_native_worker_reclaimer, start_oauth_refresh_worker,
    start_worker_environment_lease_reconciler,
};

/// Company OS HTTP composition root.
///
/// Route implementations belong to focused modules. Keeping this file as a
/// small orchestration surface makes the 500-line budget an enforceable
/// ratchet instead of a warning attached to a god-file.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(company_skills::router())
        .merge(super::skill_library::router())
        .merge(pack_registry::router())
        .merge(super::http_commands::router())
        .merge(shared_packages::router())
        .merge(super::control_plane::router())
        .merge(agent_channel::router())
        .merge(super::agent_instance::router())
        .merge(super::run_steer::router())
        .merge(dialogue_api::router())
        .merge(dialogue_continuation::router())
        .merge(diagnostics_store::router())
        .merge(runtime_daemons::router())
        .merge(runtime_console::router())
        .merge(runtime_mesh::router())
        .merge(governed_analytics::router())
        .merge(schema_catalog::router())
        .merge(crate::company_os::cxo_insights::router())
        .merge(super::http_goals::router())
        .merge(super::http_governance::router())
        .merge(super::http_tasks::router())
        .merge(super::http_company_passport::router())
        .merge(extension_registry::router())
        .merge(extension_platform::router())
        .merge(extension_transport::company_os_lifecycle_router())
        .merge(work_package_api::router())
        .merge(admission_control::router())
        .merge(agent_hooks::router())
        .merge(dev_session_leases::router())
        .merge(super::model_governance::router())
        .merge(agents::router())
        .merge(super::context::router())
        .merge(super::human_preferences::router())
        .merge(agent_runs::router())
        .merge(run_capability_actions::router())
        .merge(run_capability_evidence::router())
        .merge(provider_conversation::router())
        .merge(run_capability_actions::approval_router())
        .merge(tool_call_approvals::router())
        .merge(approval_decisions::router())
        .merge(company_journal::router())
        .merge(external_records::router())
        .merge(process_instances::router())
        .merge(host_model_handoff::router())
        .merge(runtime_control_http::router())
        .merge(super::run_tree_budget::router())
        .merge(super::model_escalation_http::router())
        .merge(run_story::router())
        .merge(surfaces::router())
        .merge(session_projection::router())
        .merge(setup_readiness::router())
        .merge(operator_utilities::router())
        .merge(super::workspace_baseline::router())
        .merge(super::workspace_security_control::router())
        .merge(papercuts::router())
        .merge(mcp_lifecycle::router())
        .merge(mcp_registry::router())
        .merge(run_execution_events::router())
        .merge(reading_store::router())
        .merge(snapshot_service::router())
        .merge(state_first_runtime::router())
        .merge(eval_packs::router())
        .merge(canonical_promotion::router())
        .merge(capability_home::router())
        .merge(cli_auth::router())
        .merge(agent_app_auth::router())
        .merge(human_access::router())
        .merge(customer_agent_access::router())
        .merge(super::outside_agents::router())
        .merge(tool_catalog::router())
        .merge(workspace_catalog::router())
        .merge(workspace_files::router())
        .merge(wait_poller::router())
        .merge(context_repo::router())
        .merge(company_memory::router())
        .merge(memory_engine::router())
        .merge(super::memory_source_watch::router())
        .merge(traces::router())
        .merge(trace_query::router())
        .merge(trace_stream::router())
        .merge(patch_registry::router())
        .merge(connectors::router())
        .merge(workflow_authoring_preview::router())
        .merge(workflow_definitions::router())
        .merge(workflow_frame_operations::router())
        .merge(workflow_frames::router())
        .merge(workflow_state::router())
        .merge(context_policy::router())
        .merge(runtime_policy_activation::router())
        .merge(runtime_policy_deltas::router())
        .merge(blob_artifacts::router())
        .merge(workflow_contract::router())
        .merge(production_readiness::router())
        .merge(super::http_onboarding::router())
        .merge(super::company_search::router())
        .merge(super::http_companies::router())
        .merge(super::http_ops::router())
        .merge(http_worker::router())
        .merge(execution_log::router())
        .merge(execution_controller::router())
        .merge(models_api::router())
        // Product families (the plugin ring). Each mounts only when its Cargo
        // feature is enabled; see `families.rs` and docs/company-os/PLUGIN_RING.md.
        .merge(families::desktop_control_routes())
        .merge(families::openapi_connector_routes())
        .merge(families::passkey_routes())
        .merge(families::fleet_telemetry_routes())
        .merge(families::email_control_plane_routes())
        .merge(families::beads_bridge_routes())
        .merge(families::external_adapter_routes())
        .merge(families::vcs_broker_routes())
        .merge(families::flywheel_routes())
        .merge(families::self_improvement_routes())
        .merge(families::review_intelligence_routes())
        .merge(families::decision_calibration_routes())
        .merge(families::scenario_lab_routes())
        .merge(families::radar_routes())
        .merge(families::execution_lane_routes())
        .merge(families::living_world_routes())
        .layer(axum::middleware::from_fn(
            super::http_ops::require_company_api_auth,
        ))
}
