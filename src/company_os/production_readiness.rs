//! Production-readiness contracts for customer-facing VertiSwarm/Company OS workflows.
//!
//! This module is deliberately non-mutating. It centralizes the gates that must be
//! satisfied before agents are allowed to perform production writes, OAuth-backed
//! connector actions, or customer-specific evidence claims.

use axum::{Json, Router, routing::get};
use serde::Serialize;

use crate::console::ConsoleState;

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/production-readiness/contract",
        get(get_contract),
    )
}

async fn get_contract() -> Json<ProductionReadinessContract> {
    Json(production_readiness_contract())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProductionReadinessContract {
    pub schema: &'static str,
    pub production_writes: WriteRollbackPolicy,
    pub oauth_polish: OAuthPolishPolicy,
    pub customer_evidence: CustomerEvidencePolicy,
    pub persona_assistant_ops: PersonaAssistantOpsPolicy,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WriteRollbackPolicy {
    pub default_mode: &'static str,
    pub required_gates: Vec<&'static str>,
    pub allowed_without_human_approval: Vec<&'static str>,
    pub blocked_until_explicit_policy: Vec<&'static str>,
    pub evidence_artifacts: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OAuthPolishPolicy {
    pub required_gates: Vec<&'static str>,
    pub token_handling: Vec<&'static str>,
    pub operator_experience: Vec<&'static str>,
    pub evidence_artifacts: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CustomerEvidencePolicy {
    pub required_artifacts: Vec<&'static str>,
    pub minimum_demo_surfaces: Vec<&'static str>,
    pub metrics_to_capture: Vec<&'static str>,
    pub forbidden_claims_without_pilot_data: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantOpsPolicy {
    pub upstream_patterns: Vec<PersonaAssistantPattern>,
    pub context_cache_layers: Vec<PersonaAssistantContextLayer>,
    pub flat_intake: PersonaAssistantFlatIntakePolicy,
    pub orchestration_layers: Vec<PersonaAssistantOrchestrationLayer>,
    pub execution_surface: PersonaAssistantExecutionSurface,
    pub required_capabilities: Vec<&'static str>,
    pub evidence_artifacts: Vec<&'static str>,
    pub blocked_claims_without_evidence: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantPattern {
    pub source: &'static str,
    pub local_adaptation: &'static str,
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantContextLayer {
    pub layer: &'static str,
    pub resident_policy: &'static str,
    pub local_sources: Vec<&'static str>,
    pub purpose: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantFlatIntakePolicy {
    pub envelope_schema: &'static str,
    pub normalized_fields: Vec<&'static str>,
    pub channel_adapters: Vec<&'static str>,
    pub routing_steps: Vec<&'static str>,
    pub equivalence_rules: Vec<&'static str>,
    pub graph_model: Vec<&'static str>,
    pub blocked_patterns: Vec<&'static str>,
    pub evidence_artifacts: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantOrchestrationLayer {
    pub layer: &'static str,
    pub role: &'static str,
    pub responsibilities: Vec<&'static str>,
    pub local_sources: Vec<&'static str>,
    pub input_artifacts: Vec<&'static str>,
    pub output_artifacts: Vec<&'static str>,
    pub evidence_required: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PersonaAssistantExecutionSurface {
    pub primary_tool_shape: &'static str,
    pub runtime_substrate: &'static str,
    pub invariants: Vec<&'static str>,
}

pub fn production_readiness_contract() -> ProductionReadinessContract {
    ProductionReadinessContract {
        schema: "company_os.production_readiness.v1",
        production_writes: WriteRollbackPolicy {
            default_mode: "dry_run_shadow",
            required_gates: vec![
                "schema_catalog_describe_source",
                "mutation_policy_declares_allowed_tables_and_columns",
                "idempotency_key_required",
                "human_approval_for_non_reversible_or_high_value_write",
                "pre_write_snapshot_or_compensating_rollback_plan",
                "post_write_verification_query",
                "run_execution_event_with_before_after_and_actor",
                "governance_event_for_approval_or_rejection",
            ],
            allowed_without_human_approval: vec![
                "read_only_select",
                "dry_run_plan",
                "validation_query",
                "rollback_plan_generation",
            ],
            blocked_until_explicit_policy: vec![
                "delete",
                "bulk_update",
                "external_payment_or_purchase",
                "email_send_to_customer",
                "credential_or_permission_change",
                "cross_tenant_data_move",
            ],
            evidence_artifacts: vec![
                "mutation_plan.json",
                "dry_run_result.json",
                "approval_event.json",
                "rollback_plan.json",
                "post_write_verification.json",
                "trace.jsonl",
            ],
        },
        oauth_polish: OAuthPolishPolicy {
            required_gates: vec![
                "provider_template_declares_scopes_and_auth_mode",
                "pkce_or_server_side_exchange_for_oauth2",
                "state_nonce_bound_to_company_and_user",
                "encrypted_token_storage_or_external_credential_provider",
                "refresh_worker_status_visible",
                "revocation_and_disconnect_path",
                "scope_diff_requires_reapproval",
            ],
            token_handling: vec![
                "never_return_raw_access_token_to_browser",
                "redact_access_token_refresh_token_api_key_and_private_key",
                "store_access_token_hint_only",
                "record_token_expires_at_and_refresh_status",
                "support_strict_mode_requiring_encrypted_credentials",
            ],
            operator_experience: vec![
                "show_connected_account_health",
                "show_granted_scopes",
                "show_last_success_and_last_failure",
                "show_reconnect_action_when_refresh_fails",
                "show_disconnect_action",
            ],
            evidence_artifacts: vec![
                "oauth_provider_manifest.json",
                "connector_account_redacted.json",
                "refresh_health.json",
                "scope_review.json",
                "disconnect_or_revocation_log.json",
            ],
        },
        customer_evidence: CustomerEvidencePolicy {
            required_artifacts: vec![
                "customer_context.md",
                "workflow_baseline.md",
                "demo_task.ndjson",
                "trace.jsonl",
                "governance.json",
                "rollback_or_repair_evidence.jsonl",
                "screenshots",
                "metrics.md",
            ],
            minimum_demo_surfaces: vec![
                "dashboard_or_browser_session",
                "schema_aware_database_read_or_guarded_write",
                "external_api_portal_email_or_document",
                "human_approval_gate",
                "trace_export",
            ],
            metrics_to_capture: vec![
                "manual_baseline_minutes",
                "agent_runtime_minutes",
                "human_interventions",
                "tool_calls",
                "error_count_before_after",
                "rollback_or_recovery_time",
                "estimated_cost_per_run",
            ],
            forbidden_claims_without_pilot_data: vec![
                "proven_40_60_percent_savings",
                "fully_autonomous_recovery",
                "liability_eliminated",
                "production_ready_for_regulated_enterprise",
            ],
        },
        persona_assistant_ops: PersonaAssistantOpsPolicy {
            upstream_patterns: vec![
                PersonaAssistantPattern {
                    source: "beads_rust",
                    local_adaptation: "repo-local task ledger with JSONL/exportable trail and agent-readable ready work",
                    status: "adapt_via_company_tasks_and_task_events",
                },
                PersonaAssistantPattern {
                    source: "beads_viewer",
                    local_adaptation: "dependency-aware triage, bottleneck insight, and next-work recommendations",
                    status: "adapt_via_company_tasks_dependencies_and_verified_runs",
                },
                PersonaAssistantPattern {
                    source: "cass_memory_system",
                    local_adaptation: "episodic run traces, working summaries, procedural playbooks, confidence decay, and anti-pattern warnings",
                    status: "adapt_via_company_memory_entries_edges_and_llm_context",
                },
                PersonaAssistantPattern {
                    source: "asupersync",
                    local_adaptation: "owned run regions, cancellation requests with bounded cleanup, rollback evidence, and deterministic replay reports",
                    status: "adapt_via_verified_runs_runtime_regions_and_rollback_policy",
                },
            ],
            context_cache_layers: vec![
                PersonaAssistantContextLayer {
                    layer: "L1_always_resident",
                    resident_policy: "keep only the common task distribution, approvals, formatting, tool discipline, and evidence rules in the live prompt",
                    local_sources: vec![
                        "AGENTS.md",
                        "production_readiness_contract",
                        "workspace_page_contract",
                        "common_task_types",
                    ],
                    purpose: "faithfully compress bread-and-butter persona assistant work without expanding the prompt",
                },
                PersonaAssistantContextLayer {
                    layer: "L2_on_demand_curated_specs",
                    resident_policy: "retrieve scoped procedural rules, recipes, integration gotchas, and customer context only when the task calls for them",
                    local_sources: vec![
                        "company_memory_entries",
                        "memory_edges",
                        "task_llm_context",
                        "skills",
                    ],
                    purpose: "serve cass-style confidence-scored playbooks and anti-patterns before execution",
                },
                PersonaAssistantContextLayer {
                    layer: "L3_raw_substrate_mining",
                    resident_policy: "use bounded mining skills for raw logs, docs, APIs, traces, and rare edge cases",
                    local_sources: vec![
                        "run_trace_jsonl",
                        "workspace_files",
                        "connector_manifests",
                        "raw_session_logs",
                    ],
                    purpose: "preserve escape-hatch depth without loading rare cases into every interaction",
                },
            ],
            flat_intake: PersonaAssistantFlatIntakePolicy {
                envelope_schema: "company_os.task_envelope.v1",
                normalized_fields: vec![
                    "source",
                    "source_ref",
                    "intent",
                    "priority",
                    "project_hint",
                    "customer_hint",
                    "evidence_refs",
                    "dedupe_keys",
                    "tags",
                ],
                channel_adapters: vec!["email", "dm", "ticket", "browser", "file", "manual"],
                routing_steps: vec![
                    "normalize_channel_payload_to_task_envelope",
                    "resolve_equivalence_against_existing_beads",
                    "route_to_existing_bead_existing_project_or_new_root_bead",
                    "attach_tags_typed_edges_and_evidence_refs",
                    "invoke_l2_planner_only_when_dag_expansion_is_needed",
                    "invoke_l3_workers_only_after_bead_routing_and_gates",
                ],
                equivalence_rules: vec![
                    "same_customer_and_external_ref_is_equivalent",
                    "same_url_or_file_hash_is_equivalent",
                    "same_intent_project_and_close_embedding_is_likely_equivalent",
                    "same_failure_mode_and_surface_is_related_incident_cluster",
                    "human_can_merge_split_or_override_equivalence",
                ],
                graph_model: vec![
                    "beads_are_flat_nodes",
                    "hierarchy_is_a_projection_from_tags_and_typed_edges",
                    "projects_epics_subtasks_and_workstreams_are_views_not_nested_swarms",
                    "use_edges_duplicates_blocks_belongs_to_requires_verifier_related_to",
                    "graph_unification_applies_equivalence_before_planning",
                ],
                blocked_patterns: vec![
                    "swarm_per_intake_channel",
                    "duplicated_email_dm_ticket_routing_logic",
                    "nested_intake_swarms",
                    "subtask_tree_as_source_of_truth",
                    "planner_dispatch_before_equivalence_resolution",
                ],
                evidence_artifacts: vec![
                    "task_envelope.json",
                    "equivalence_report.json",
                    "bead_routing_decision.json",
                    "graph_unification_patch.json",
                    "tag_edge_projection.json",
                ],
            },
            orchestration_layers: vec![
                PersonaAssistantOrchestrationLayer {
                    layer: "L1_mechanism_manager",
                    role: "Mechanism Manager",
                    responsibilities: vec![
                        "maintain_global_bead_registry_and_project_lineage",
                        "route_normalized_task_envelopes_after_equivalence_resolution",
                        "project_flat_beads_into_projects_epics_and_workstreams_with_tags_and_edges",
                        "route_goals_signals_and_cache_misses_to_the_right_planner",
                        "spawn_join_and_cancel_owned_swarms",
                        "promote_verified_outcomes_into_system_memory",
                    ],
                    local_sources: vec![
                        "company_tasks",
                        "task_events",
                        "run_events",
                        "company_memory_entries",
                        "production_readiness_contract",
                    ],
                    input_artifacts: vec![
                        "task_envelope.json",
                        "equivalence_report.json",
                        "operator_goal.md",
                        "customer_context.md",
                        "system_memory_snapshot.json",
                    ],
                    output_artifacts: vec![
                        "bead_registry_snapshot.json",
                        "bead_routing_decision.json",
                        "tag_edge_projection.json",
                        "swarm_routing_decision.json",
                        "mechanism_manager_trace.jsonl",
                    ],
                    evidence_required: vec![
                        "all_intake_channels_normalize_to_one_task_envelope_schema",
                        "equivalence_resolution_runs_before_l2_planning_or_l3_execution",
                        "hierarchy_is_tags_and_typed_edges_not_nested_intake_swarms",
                        "every_spawn_has_parent_run_or_region",
                        "every_route_has_source_goal_and_target_planner",
                        "memory_promotion_has_confidence_and_counterexample_path",
                    ],
                },
                PersonaAssistantOrchestrationLayer {
                    layer: "L2_planners",
                    role: "Planners",
                    responsibilities: vec![
                        "convert_prd_rfc_epics_tasks_ac_edge_cases_into_adaptive_dag",
                        "resolve_dependencies_critical_path_and_ready_work",
                        "adapt_plan_after_worker_outcomes_and_verifier_feedback",
                        "declare_human_approval_and_rollback_gates_before_execution",
                    ],
                    local_sources: vec![
                        "company_task_dependencies",
                        "beads_viewer_style_graph_insights",
                        "procedural_memory_playbooks",
                        "customer_evidence_pack",
                    ],
                    input_artifacts: vec![
                        "PRD.md",
                        "RFC.md",
                        "epics.json",
                        "acceptance_criteria.md",
                        "edge_cases.md",
                    ],
                    output_artifacts: vec![
                        "dag_plan.json",
                        "ready_work_snapshot.json",
                        "approval_gate_plan.json",
                    ],
                    evidence_required: vec![
                        "ready_work_selection_names_dependencies_and_unblocked_value",
                        "plan_revision_records_worker_feedback_and_verifier_verdict",
                        "high_risk_tasks_include_human_gate_and_rollback_plan",
                    ],
                },
                PersonaAssistantOrchestrationLayer {
                    layer: "L3_workers",
                    role: "Tool Builder / Tool User / Verifier",
                    responsibilities: vec![
                        "execute_parallel_bounded_tasks_in_owned_regions",
                        "build_missing_tools_only_when_no_existing_tool_or_skill_fits",
                        "use_tools_against_dashboard_database_browser_and_document_surfaces",
                        "verify_outputs_with_structural_checkpoints_before_reporting_upward",
                    ],
                    local_sources: vec![
                        "skills",
                        "workspace_files",
                        "connector_manifests",
                        "dashboard_browser_sessions",
                        "database_schema_catalogs",
                    ],
                    input_artifacts: vec![
                        "worker_task_contract.json",
                        "tool_permissions.json",
                        "evidence_requirements.json",
                    ],
                    output_artifacts: vec![
                        "worker_outcome_report.json",
                        "tool_evidence.jsonl",
                        "verifier_verdict.json",
                        "rollback_or_repair_evidence.jsonl",
                    ],
                    evidence_required: vec![
                        "tool_builder_user_and_verifier_roles_are_explicit",
                        "no_worker_completion_without_tool_or_verifier_evidence",
                        "outcomes_report_upward_to_l2_and_l1_feedback_paths",
                    ],
                },
            ],
            execution_surface: PersonaAssistantExecutionSurface {
                primary_tool_shape: "single_execute_or_dispatch_plan",
                runtime_substrate: "asupersync_style_owned_regions",
                invariants: vec![
                    "one_powerful_tool_over_many_ambient_tools",
                    "single_task_envelope_before_bead_routing",
                    "flat_beads_with_tags_and_typed_edges_over_nested_swarms",
                    "l1_define_direct_l2_plan_adapt_l3_execute_report",
                    "background_work_is_owned_and_joinable",
                    "wait_and_cancel_are_first_class",
                    "dry_run_lab_mode_before_real_integrations",
                    "two_phase_effects_for_customer_visible_writes",
                    "structured_diff_lint_and_review_feedback",
                ],
            },
            required_capabilities: vec![
                "task_state_is_local_first_and_exportable",
                "intake_channels_normalize_to_single_task_envelope",
                "graph_equivalence_runs_before_bead_routing",
                "beads_stay_flat_hierarchy_is_tags_edges_and_views",
                "swarms_are_for_execution_and_verification_not_ingestion",
                "ready_work_is_dependency_aware",
                "context_cache_declares_l1_l2_l3_boundaries",
                "three_layer_orchestrator_declares_l1_l2_l3_roles",
                "mechanism_manager_routes_planners_and_worker_feedback",
                "planners_maintain_prd_rfc_epic_task_ac_edge_case_dag",
                "workers_declare_tool_builder_tool_user_and_verifier_roles",
                "single_powerful_execution_surface_is_preferred",
                "persona_context_uses_scoped_memory_not_global_prompt_stuffing",
                "memory_promotion_has_evidence_confidence_and_anti_pattern_path",
                "run_children_are_owned_by_a_parent_run_or_region",
                "cancellation_records_drain_finalize_and_cleanup_budget",
                "writes_use_two_phase_plan_approve_commit_verify",
                "workspace_files_can_attach_parse_cite_and_review_evidence",
            ],
            evidence_artifacts: vec![
                "task_ledger.jsonl",
                "task_envelope.json",
                "equivalence_report.json",
                "bead_routing_decision.json",
                "graph_unification_patch.json",
                "tag_edge_projection.json",
                "ready_work_snapshot.json",
                "dependency_graph.json",
                "persona_context.json",
                "memory_promotion_evidence.json",
                "anti_pattern_warning.json",
                "region_run_report.json",
                "cancellation_drain_report.json",
                "context_cache_snapshot.json",
                "bead_registry_snapshot.json",
                "dag_plan.json",
                "worker_outcome_report.json",
                "verifier_verdict.json",
                "single_tool_execution_plan.json",
                "rollback_plan.json",
                "workspace_evidence_pack",
            ],
            blocked_claims_without_evidence: vec![
                "agent_has_durable_cross_session_memory",
                "agent_selected_highest_leverage_next_work",
                "agent_run_has_no_orphaned_subtasks",
                "agent_cancellation_is_lossless",
                "persona_can_autonomously_write_customer_systems",
                "intake_channels_spawn_independent_swarms",
                "subtasks_are_the_canonical_hierarchy",
            ],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_writes_are_dry_run_and_approval_gated() {
        let contract = production_readiness_contract();
        assert_eq!(contract.production_writes.default_mode, "dry_run_shadow");
        assert!(
            contract
                .production_writes
                .required_gates
                .contains(&"idempotency_key_required")
        );
        assert!(
            contract
                .production_writes
                .required_gates
                .contains(&"pre_write_snapshot_or_compensating_rollback_plan")
        );
        assert!(
            contract
                .production_writes
                .blocked_until_explicit_policy
                .contains(&"delete")
        );
        assert!(
            !contract
                .production_writes
                .allowed_without_human_approval
                .contains(&"update")
        );
    }

    #[test]
    fn oauth_contract_never_exposes_raw_tokens() {
        let contract = production_readiness_contract();
        assert!(
            contract
                .oauth_polish
                .token_handling
                .contains(&"never_return_raw_access_token_to_browser")
        );
        assert!(
            contract
                .oauth_polish
                .required_gates
                .contains(&"state_nonce_bound_to_company_and_user")
        );
        assert!(
            contract
                .oauth_polish
                .required_gates
                .contains(&"revocation_and_disconnect_path")
        );
    }

    #[test]
    fn customer_evidence_blocks_unproven_savings_claims() {
        let contract = production_readiness_contract();
        assert!(
            contract
                .customer_evidence
                .minimum_demo_surfaces
                .contains(&"human_approval_gate")
        );
        assert!(
            contract
                .customer_evidence
                .metrics_to_capture
                .contains(&"manual_baseline_minutes")
        );
        assert!(
            contract
                .customer_evidence
                .forbidden_claims_without_pilot_data
                .contains(&"proven_40_60_percent_savings")
        );
    }

    #[test]
    fn persona_assistant_ops_adapts_task_memory_and_async_sidecars() {
        let contract = production_readiness_contract();
        let sources: Vec<&str> = contract
            .persona_assistant_ops
            .upstream_patterns
            .iter()
            .map(|pattern| pattern.source)
            .collect();
        for source in [
            "beads_rust",
            "beads_viewer",
            "cass_memory_system",
            "asupersync",
        ] {
            assert!(
                sources.contains(&source),
                "missing upstream pattern {source}"
            );
        }
        assert!(
            contract
                .persona_assistant_ops
                .required_capabilities
                .contains(&"context_cache_declares_l1_l2_l3_boundaries")
        );
        assert_eq!(
            contract.persona_assistant_ops.flat_intake.envelope_schema,
            "company_os.task_envelope.v1"
        );
        assert!(
            contract
                .persona_assistant_ops
                .flat_intake
                .normalized_fields
                .contains(&"dedupe_keys")
        );
        assert!(
            contract
                .persona_assistant_ops
                .flat_intake
                .equivalence_rules
                .contains(&"same_customer_and_external_ref_is_equivalent")
        );
        assert!(
            contract
                .persona_assistant_ops
                .flat_intake
                .graph_model
                .contains(&"beads_are_flat_nodes")
        );
        assert!(
            contract
                .persona_assistant_ops
                .flat_intake
                .blocked_patterns
                .contains(&"swarm_per_intake_channel")
        );
        assert!(
            contract
                .persona_assistant_ops
                .execution_surface
                .invariants
                .contains(&"one_powerful_tool_over_many_ambient_tools")
        );
        assert!(
            contract
                .persona_assistant_ops
                .context_cache_layers
                .iter()
                .any(|layer| layer.layer == "L2_on_demand_curated_specs")
        );
        assert!(
            contract
                .persona_assistant_ops
                .orchestration_layers
                .iter()
                .any(|layer| layer.layer == "L1_mechanism_manager"
                    && layer.role == "Mechanism Manager"
                    && layer
                        .output_artifacts
                        .contains(&"bead_registry_snapshot.json"))
        );
        assert!(
            contract
                .persona_assistant_ops
                .orchestration_layers
                .iter()
                .any(|layer| layer.layer == "L2_planners"
                    && layer.input_artifacts.contains(&"PRD.md")
                    && layer.output_artifacts.contains(&"dag_plan.json"))
        );
        assert!(
            contract
                .persona_assistant_ops
                .orchestration_layers
                .iter()
                .any(|layer| layer.layer == "L3_workers"
                    && layer.role == "Tool Builder / Tool User / Verifier"
                    && layer
                        .output_artifacts
                        .contains(&"worker_outcome_report.json"))
        );
        assert!(
            contract
                .persona_assistant_ops
                .execution_surface
                .invariants
                .contains(&"l1_define_direct_l2_plan_adapt_l3_execute_report")
        );
        assert!(
            contract
                .persona_assistant_ops
                .required_capabilities
                .contains(&"persona_context_uses_scoped_memory_not_global_prompt_stuffing")
        );
        assert!(
            contract
                .persona_assistant_ops
                .required_capabilities
                .contains(&"cancellation_records_drain_finalize_and_cleanup_budget")
        );
        assert!(
            contract
                .persona_assistant_ops
                .blocked_claims_without_evidence
                .contains(&"agent_cancellation_is_lossless")
        );
    }
}
