//! Company OS API — PostgreSQL-backed **operational graph** per `company_id` (companies, goals, tasks,
//! memory, spend, workforce, `llm-context`, governance events, etc.).
//!
//! **Product contract:** this store is the canonical world model for a company; optional global
//! `/api/paperclip/*` is demo/experiment — do not treat it as a second source of truth in UIs.
//! See `docs/company-os/world-model-and-intelligence.md`.
//!
//! Enable with `HSM_COMPANY_OS_DATABASE_URL=postgres://...`. Migrations in `migrations/` run on startup.

pub(crate) mod adaptive_retrieval;
pub use adaptive_retrieval::RetrievalIntent;
pub mod acp_refusal_recorder;
pub mod adapter_protocol;
mod admission_control;
pub mod adoption_packets;
pub mod agent_channel;
pub mod agent_chat_completion;
mod agent_chat_continuation;
pub mod agent_chat_queue;
mod agent_chat_skill_routing;
pub mod agent_file_leases;
mod agent_hooks;
mod agent_instance;
mod agent_oversight;
mod agent_runs;
mod agent_runtime;
#[cfg(feature = "agent-substrate")]
pub(crate) mod agent_substrate_state;
pub mod agent_transport_adapter;
mod agents;
pub mod asupersync_region;
#[cfg(unix)]
pub mod attended_session;
pub mod chat_history;
pub mod chat_memory;
pub mod chat_memory_store;
mod coaching_context;
mod human_preferences;
mod provider_conversation;
mod run_capability_actions;
mod run_capability_evidence;
pub(crate) mod run_capability_grant;
pub(crate) mod run_untrusted_ingest;
mod summary_tree;
#[cfg(feature = "asupersync-runtime")]
pub use hsm_asupersync_runtime_adapter as asupersync_runtime_adapter;
mod agent_app_auth;
pub mod background_jobs;
pub mod bead_correlation;
pub(crate) mod bead_outbox;
mod blob_artifacts;
pub mod board;
mod bundle;
mod business_data;
pub mod canonical_promotion;
pub mod capability_home;
mod capability_integrity;
pub(crate) mod ccir_registry;
pub(crate) mod claim_preparation;
mod cli_auth;
pub mod code_mode_driver;
pub mod code_mode_receipts;
pub mod code_mode_session;
pub mod code_mode_transport;
pub mod coding_primitives;
pub mod coding_worker_adapter;
pub mod coding_worker_runtime;
pub mod colgrep_bridge;
pub mod compaction_evidence;
pub mod compaction_guidelines;
pub(crate) mod company_capacity;
pub(crate) mod company_erasure;
#[cfg(test)]
mod company_erasure_tests;
mod company_memory;
#[cfg(test)]
pub(crate) use company_memory::attest_memory_human_for_tests;
pub(crate) mod company_navigator;
mod company_resilience;
mod customer_agent_access;
pub mod edit_format_selection;
// `pub` (not `pub(crate)`): the hsm_console bin crate starts the canary daemon.
pub mod company_skills;
pub mod config_contract;
pub mod control_liveness;
#[cfg_attr(
    not(test),
    deprecated(
        note = "use company_os::vcs_broker governed workspace cloning; this compatibility API does not provide atomic publication or ledger receipts"
    )
)]
pub mod cow_workspace;
pub mod mcp_discovery;
mod mcp_lifecycle;
mod mcp_registry;
pub mod mcp_transport;
mod operational_health;
mod operator_utilities;
mod papercuts;
pub(crate) mod research_workflow;
pub mod run_advisor;
pub(crate) mod workspace_baseline;
// One durable cancellation primitive for run trees, agents and whole companies.
pub(crate) mod run_cancellation;
pub mod run_fork;
pub mod run_fork_execution;
mod run_story;
pub mod session_gateway;
pub mod session_kernel;
mod session_projection;
pub(crate) mod setup_readiness;
pub mod skill_library;
mod surfaces;
// Living world: prompt-built definitions, checks, decisions and calls (family `living-world`).
mod world_http;
// The single authority for run-status terminality. Every Rust and SQL site that
// decides whether a status stamps `finished_at` derives from `RunStatus::is_finished`
// (bead `hsm-run-lifecycle-terminality-authority-u2q.1`).
pub mod prompt_prefix;
pub mod run_status;
pub mod run_steer;
pub mod run_tree_budget;
// The single authority for task-state vocabulary and transitions. Raw
// `SET state='…'` writers on `tasks` outside this module are ratcheted down by
// `scripts/check-task-state-authority.sh`.
pub mod task_state;
// Append-only receipts of what the context compiler gave each run.
pub mod context_manifest_ledger;
// Generated, outbound-only Markdown review artifacts; Postgres remains authoritative.
pub(crate) mod context_projection;
// Read surface over the trigger-written skill version history.
pub(crate) mod shared_packages;
pub mod skill_version_history;
// The parent->child run primitive for governed subagent delegation
// (bead `hsm-governed-subagent-delegation-5pp6`).
pub mod subagent_delegation;
// Crate-internal so the retrieval benchmark (`src/eval`) can measure the REAL
// `reciprocal_rank_fusion_weighted` rather than reimplementing it
// (bead `hsm-memory-retrieval-benchmark-1lq`).
mod account_connectors;
pub mod application_kernel;
pub mod application_workflows;
pub mod company_memory_hybrid; // pub: used by src/bin/hsm_memory_embed_backfill.rs
mod company_ralph;
pub mod company_search;
mod connector_oauth;
mod connectors;
pub mod context;
pub mod context_map_peek;
mod context_map_promotion;
mod context_policy;
mod context_repo;
mod control_plane;
pub(crate) mod credential_bindings;
pub mod credential_service;
mod customer_intake;
pub mod cxo_insights;
pub mod daemon_auth;
pub mod daemon_scheduler;
mod db_intelligence;
pub mod dead_star;
#[cfg(feature = "decision-calibration")]
mod decision_action_bindings_http;
#[cfg(feature = "decision-calibration")]
pub(crate) mod decision_calibration;
#[cfg(feature = "self-improvement")]
mod decision_curation;
mod decision_episodes_http;
pub(crate) mod decision_evidence;
#[cfg(feature = "decision-calibration")]
mod decision_outcomes_http;
pub mod desktop_control;
pub mod detached_work;
mod dev_session_leases;
mod diagnostics_store;
pub mod dialogue_api;
pub mod dialogue_continuation;
pub mod dialogue_ingest;
pub mod dialogue_migration;
pub mod dialogue_store;
pub mod document_parse;
pub mod dsh_adaptation_catalog;
pub mod dynamic_workflow;
pub mod effective_guardrails;
pub mod email_control_plane;
mod enterprise_context;
mod env_flags;
mod eval_harness;
mod eval_packs;
mod event_provenance;
pub mod fleet_telemetry;
mod improvement_episodes_http;
#[cfg(feature = "self-improvement")]
mod model_releases;
#[cfg(feature = "self-improvement")]
mod training_datasets;

// One test per escalation-emitting site, calling the same named seams the
// production paths call (bead hsm-doctrine-escalation-envelope-66ki).
#[cfg(test)]
mod escalation_site_tests;
pub mod event_schema_registry;
pub mod event_signatures;
pub mod executable_plan_runtime;
pub mod executable_plan_store;
pub mod execution_controller;
pub(crate) mod execution_intent;
pub mod execution_log;
mod executor_bridge;
pub(crate) mod expected_loss;
pub mod extension_artifacts;
pub mod extension_effects;
pub mod extension_host;
pub mod extension_host_dispatch;
pub mod extension_platform;
pub mod extension_policy;
pub mod extension_provider_authority;
pub mod extension_registry;
pub mod extension_rollout;
pub mod extension_state;
pub mod extension_telemetry;
pub mod extension_transport;
pub mod extension_trust;
#[cfg(feature = "wasi-plugins")]
pub mod extension_wasi_broker;
pub mod external_adapter;
mod flat_intake;
pub(crate) mod flywheel_calibration;
pub(crate) mod flywheel_context;
pub(crate) mod flywheel_dynamics;
mod flywheel_outcome_lineage;
pub(crate) mod flywheel_selector;
pub mod gateway;
mod gepa_service;
pub mod goal_graph;
pub(crate) mod integration_executor;
mod operator_notice;
pub mod workbench_store;
// GOVERNANCE.md is generated and drift-checked by the test suite; it is not a
// runtime route or authority dependency.
pub(crate) mod command_dispatch;
pub(crate) mod company_journal;
pub(crate) mod external_records;
#[cfg(test)]
pub(crate) mod governance_doc;
pub mod governance_revisions;
mod governed_analytics;
pub mod governed_diff_review;
pub(crate) mod governed_effect;
pub(crate) mod governed_execution_admission;
pub mod governed_prompt;
mod grounded_answer;
pub(crate) mod handoff_brief;
mod hitl_scheduler;
pub mod host_model_binding;
mod host_model_handoff;
mod http_api;
mod http_commands;
mod http_companies;
mod http_company_passport;
mod http_goals;
mod http_governance;
mod http_helpers;
mod http_onboarding;
mod http_ops;
mod http_tasks;
mod http_worker;
mod human_access;
pub mod identity;
pub(crate) mod intelligence_operator;
pub mod intelligence_signals;
mod interrupted_effects;
pub(crate) mod investor_demo;
pub mod ledger_checkpoints;
pub mod markdown_toc;
pub(crate) mod memory_admission;
pub mod memory_arbitrator;
pub(crate) mod memory_communities;
pub mod memory_consolidation;
pub(crate) mod memory_engine;
pub mod memory_jsonld;
pub(crate) mod memory_ppr;
pub mod memory_retrieval; // pub: used by src/bin/hsm_memory_embed_backfill.rs
pub mod memory_source_watch;
pub(crate) mod memory_summaries;
pub mod model_escalation;
pub mod model_escalation_http;
pub mod model_gateway;
pub mod model_governance;
pub mod models_api;
pub mod native_api;
pub mod native_runtime_adapter;
pub mod news_digest;
pub mod news_digest_generation;
pub mod news_feed;
pub(crate) mod observed_si_cycle;
pub mod onboarding_contracts;
mod outcome_quality;
mod outside_agents;
pub(crate) mod pack_registry;
mod policy_rules;
pub(crate) mod process_instances;
pub mod workspace_effect;
/// Provider-neutral pack discovery and governed context compilation.
pub use company_os_core::pack;
mod approval_decisions;
pub mod live_scoring;
mod openapi_connector;
pub mod operator_turn_routing;
pub mod otel_projection;
pub(crate) mod outcome_radar;
mod paperclip_import;
mod paperclip_parity;
#[cfg(feature = "paperclip-experiments")]
pub mod paperclip_sync;
mod patch_registry;
mod pdf_text;
pub(crate) mod pre_write_guardrails;
mod principal_presentation;
pub mod production_readiness;
mod promotion_gates;
mod promotion_registry;
pub mod prompt_receipts;
pub(crate) mod provider_cassette;
pub mod provider_recovery;
mod python_ffi;
pub mod quality_ratchet;
pub mod reading_diff;
pub mod reading_generation;
pub mod reading_store;
pub mod region_promotion_gate;
pub mod region_runtime;
pub mod replanner;
pub mod reputation_outbox;
pub mod reputation_v1;
pub mod retention_collector;
pub mod review_annotation_store;
pub mod review_artifacts;
pub mod review_calibration;
pub mod review_calibration_store;
pub mod review_delivery;
pub mod review_delivery_store;
pub mod review_intelligence;
pub mod review_manifest;
pub mod review_maps;
pub mod review_readiness;
pub mod review_readiness_store;
pub mod review_rollout_eval;
pub(crate) mod risk_posture;
mod rlm_repl;
mod rlm_tools_bridge;
pub mod run_execution_events;
pub mod runtime_composition;
mod runtime_console;
pub mod runtime_control_http;
pub mod runtime_control_protocol;
pub mod runtime_daemons;
pub mod runtime_event;
mod runtime_mesh;
mod runtime_policy;
mod runtime_policy_activation;
pub mod runtime_policy_apply;
mod runtime_policy_deltas;
mod scenario_lab;
pub mod schema_catalog;
mod script_run;
pub mod searxng;
pub mod self_improvement;
mod sentinel;
mod separate_verifier;
pub mod signing_broker;
mod snapshot_service;
mod spend;
pub(crate) mod spend_identity;
pub mod spend_projection;
pub(crate) mod sql_read_policy;
pub mod state_first_runtime;
pub mod step_events;
mod store_promotion;
mod structured_runtime;
pub(crate) mod system_receipts;
pub(crate) mod task_admission;
pub(crate) mod task_evidence;
pub(crate) mod task_note_fence;
pub(crate) mod task_terminal_settlement;
pub mod tenant;
pub(crate) mod tool_call_approvals;
mod tool_catalog;
pub mod tool_cycle_journal;
pub mod tool_cycle_resume;
pub mod trace2skill_bridge;
pub(crate) mod trace_derivation_reconciler;
mod trace_query;
pub mod trace_router;
mod trace_skill_promotion;
pub mod trace_store;
mod trace_stream;
mod traces;
mod trigger_check;
mod trigger_delivery;
pub mod ttsr;
mod ttsr_runtime;
mod typed_combinator_controller;
pub mod validation_broker;
// The typed validator contract is intentionally staged until the ToolRegistry
// owns its process adapter, sandbox, cancellation, and refusal-receipt seam.
pub mod cow_shell_adapter;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod validator_runner;
pub mod vcs_backend;
pub mod vcs_broker;
mod vcs_rewind;
pub mod vcs_workspace_ledger;
pub mod vendor_cli_lane;
pub mod wait_poller;
pub(crate) mod weakness_selection;
pub mod web_run_api;
pub mod web_run_egress;
pub mod web_search_gateway;
pub mod webauthn;
pub(crate) mod webauthn_api;
mod work_package_api;
pub mod work_package_governance;
pub mod work_packages;
pub mod work_wake;
pub(crate) mod worker_environment_lease;
pub mod worker_kill_switch;
pub mod worker_lane;
pub mod worker_supervisor;
mod workflow_authoring_preview;
pub mod workflow_contract;
mod workflow_definitions;
pub mod workflow_economics;
mod workflow_frame_operations;
mod workflow_frames;
mod workflow_state;
mod workspace_catalog;
#[cfg(test)]
pub(crate) use workspace_catalog::credential_env_lock;
pub(crate) use workspace_catalog::decrypt_company_secret_stored_for;
mod workspace_files;
pub mod workspace_hashline;
pub(crate) mod workspace_lease;
pub mod workspace_publish_journal;

use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::sse::{Event, KeepAlive, Sse},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
pub use bundle::{export_bundle, import_bundle as run_import_bundle, CompanyBundle, ImportRequest};
use chrono::{Datelike, Utc};
use futures_util::stream;
pub use runtime_policy_activation::active_runtime_policy_document;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
pub use spend::{record_llm_spend, spawn_record_llm_spend};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use std::path::{Path as StdPath, PathBuf};
use uuid::Uuid;

use self::runtime_policy::{operator_worker_timeout_secs, shipping_verdict_present};
use self::typed_combinator_controller::apply_typed_combinator_controller;
use crate::console::ConsoleState;
use crate::personal::gateway::{Message, Platform};
use crate::personal::ops_config::{
    heartbeat_state_path, load_heartbeat_state, load_ops_config, resolve_ops_config_path,
    BudgetScope,
};
use crate::personal::EnhancedPersonalAgent;

/// Max size for `companies.context_markdown` (POST/PATCH body).
const MAX_COMPANY_CONTEXT_MARKDOWN_BYTES: usize = 512 * 1024;

pub use company_os_core::database::{
    connect_optional, connect_optional_for_migration, connect_optional_pools,
    connect_optional_with_migrations, CompanyDatabasePools,
};

pub use daemon_scheduler::start_daemon_scheduler;
pub use execution_controller::start_execution_controller_supervisor;
pub(crate) use http_api::require_company_api_auth;
pub(crate) use http_api::require_company_mutation_admission;
pub(super) use http_api::{build_llm_vision_alignment_addon, derive_issue_key_prefix};
pub use http_api::{
    router, start_automation_worker, start_native_worker_reclaimer, start_oauth_refresh_worker,
    start_worker_environment_lease_reconciler,
};
pub(super) use http_goals::compute_goal_ancestry_tx;
pub(super) use http_helpers::{
    bad_request, db_err, no_db, not_found, tenant_context_db_err, verify_company,
};
pub(super) use http_tasks::{
    next_task_display_number_tx, normalize_capability_refs, workspace_attachment_paths_json,
    TaskRow,
};
pub(super) use http_worker::{
    post_task_run_telemetry, ExecuteTaskWorkerBody, PostRunTelemetryBody,
};
pub(crate) use principal_presentation::require_presented_principal;
pub use ttsr_runtime::start_worker as start_ttsr_worker;
