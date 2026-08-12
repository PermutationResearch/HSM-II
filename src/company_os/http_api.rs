use super::*;

// Compatibility exports keep focused routes on `http_api::*` while ownership moves to new seams.
pub(crate) use super::http_companies::{
    bootstrap_company_skills, build_llm_vision_alignment_addon, derive_issue_key_prefix,
};
#[cfg(test)]
pub(crate) use super::http_ops::PRINCIPAL_COMPANY_HEADER;
pub(crate) use super::http_ops::{
    emit_task_event, enforce_runtime_budget_stop, lock_mutation_authority_tx,
    require_company_api_auth, require_company_mutation_admission, revalidate_mutation_admission_tx,
    VerifiedMutationAdmission,
};
pub use super::http_ops::{
    start_automation_worker, start_native_worker_reclaimer, start_oauth_refresh_worker,
};

/// Company OS HTTP composition root.
///
/// Route implementations belong to focused modules. Keeping this file as a
/// small orchestration surface makes the 500-line budget an enforceable
/// ratchet instead of a warning attached to a god-file.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(trigger_delivery::public_webhook_router())
        .merge(super::control_plane::router())
        .merge(agent_channel::router())
        .merge(super::run_steer::router())
        .merge(bead_correlation::router())
        .merge(bead_outbox::router())
        .merge(web_run_api::router())
        .merge(dialogue_api::router())
        .merge(board::router())
        .merge(runtime_daemons::router())
        .merge(runtime_console::router())
        .merge(runtime_mesh::router())
        .merge(intelligence_operator::router())
        .merge(business_data::router())
        .merge(db_intelligence::router())
        .merge(governed_analytics::router())
        .merge(schema_catalog::router())
        .merge(scenario_lab::router())
        .merge(customer_intake::router())
        .merge(crate::company_os::cxo_insights::router())
        .merge(super::http_goals::router())
        .merge(super::http_governance::router())
        .merge(super::http_tasks::router())
        // Company OS-native external adapter lane:
        // GET /api/company/external-adapter/contract
        // POST /api/company/external-adapter/diagnose
        .merge(external_adapter::router())
        .merge(extension_registry::router())
        .merge(extension_transport::company_os_lifecycle_router())
        .merge(paperclip_parity::router())
        .merge(work_package_api::router())
        .merge(validation_broker::router())
        .merge(admission_control::router())
        .merge(super::flywheel_selector::router())
        .merge(super::flywheel_context::router())
        .merge(super::flywheel_calibration::router())
        .merge(super::flywheel_dynamics::router())
        .merge(super::goal_graph::router())
        .merge(super::model_governance::router())
        .merge(super::quality_ratchet::router())
        .merge(dead_star::router())
        .merge(agents::router())
        .merge(agent_runs::router())
        .merge(run_execution_events::router())
        .merge(vcs_rewind::router())
        .merge(review_artifacts::router())
        .merge(review_intelligence::router())
        .merge(review_maps::router())
        .merge(review_calibration_store::router())
        .merge(review_delivery_store::router())
        .merge(review_readiness_store::router())
        .merge(reading_store::router())
        .merge(snapshot_service::router())
        .merge(eval_packs::router())
        .merge(gepa_service::router())
        .merge(intelligence_signals::router())
        .merge(self_improvement::router())
        .merge(sentinel::router())
        .merge(store_promotion::router())
        .merge(canonical_promotion::router())
        .merge(promotion_registry::router())
        .merge(tool_catalog::router())
        .merge(workspace_catalog::router())
        .merge(workspace_files::router())
        .merge(wait_poller::router())
        .merge(context_repo::router())
        .merge(company_memory::router())
        .merge(memory_engine::router())
        .merge(traces::router())
        .merge(patch_registry::router())
        .merge(connectors::router())
        .merge(trigger_delivery::router())
        .merge(executor_bridge::router())
        .merge(openapi_connector::router())
        .merge(workflow_state::router())
        .merge(context_policy::router())
        .merge(runtime_policy_activation::router())
        .merge(runtime_policy_deltas::router())
        .merge(trace_skill_promotion::router())
        .merge(context_map_promotion::router())
        .merge(blob_artifacts::router())
        .merge(trace_router::router())
        .merge(hitl_scheduler::router())
        .merge(workflow_contract::router())
        .merge(production_readiness::router())
        .merge(super::http_onboarding::router())
        .merge(super::company_search::router())
        .merge(super::http_companies::router())
        .merge(super::http_ops::router())
        .merge(http_worker::router())
        .merge(execution_log::router())
        .merge(execution_controller::router())
        .merge(rlm_tools_bridge::router())
        .merge(models_api::router())
        .layer(axum::middleware::from_fn(
            super::http_ops::require_company_api_auth,
        ))
}
