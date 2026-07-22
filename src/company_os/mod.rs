//! Company OS API — PostgreSQL-backed **operational graph** per `company_id` (companies, goals, tasks,
//! memory, spend, workforce, `llm-context`, governance events, etc.).
//!
//! **Product contract:** this store is the canonical world model for a company; optional global
//! `/api/paperclip/*` is demo/experiment — do not treat it as a second source of truth in UIs.
//! See `docs/company-os/world-model-and-intelligence.md`.
//!
//! Enable with `HSM_COMPANY_OS_DATABASE_URL=postgres://...`. Migrations in `migrations/` run on startup.

pub mod agent_channel;
pub mod agent_definitions;
pub mod agent_file_leases;
mod agent_runs;
mod agent_runtime;
pub mod agent_transport_adapter;
mod agents;
pub mod asupersync_region;
pub mod bead_correlation;
pub(crate) mod bead_outbox;
mod blob_artifacts;
pub mod board;
mod bundle;
mod business_data;
pub mod canonical_promotion;
pub mod code_mode_driver;
pub mod code_mode_receipts;
pub mod code_mode_transport;
pub mod coding_primitives;
pub mod coding_worker_adapter;
pub mod coding_worker_runtime;
pub mod colgrep_bridge;
mod company_memory;
// Crate-internal so the retrieval benchmark (`src/eval`) can measure the REAL
// `reciprocal_rank_fusion_weighted` rather than reimplementing it
// (bead `hsm-memory-retrieval-benchmark-1lq`).
pub(crate) mod company_memory_hybrid;
mod company_ralph;
mod connectors;
pub mod context_map_peek;
mod context_map_promotion;
mod context_policy;
mod context_repo;
pub mod credential_service;
mod customer_intake;
pub mod cxo_insights;
pub mod daemon_auth;
pub mod daemon_scheduler;
mod db_intelligence;
pub mod dead_star;
pub mod dialogue_api;
pub mod dialogue_migration;
pub mod dialogue_store;
pub mod document_parse;
pub mod dynamic_workflow;
mod env_flags;
mod eval_harness;
mod eval_packs;
pub mod execution_controller;
pub mod execution_log;
mod executor_bridge;
pub mod extension_host;
pub mod extension_host_dispatch;
pub mod extension_trust;
pub mod external_adapter;
mod flat_intake;
pub(crate) mod flywheel_context;
pub(crate) mod flywheel_selector;
mod gepa_service;
pub mod goal_graph;
pub mod governed_diff_review;
mod hitl_scheduler;
mod http_api;
mod http_goals;
mod http_governance;
mod http_helpers;
mod http_tasks;
mod http_worker;
pub mod identity;
mod intelligence_operator;
pub mod intelligence_signals;
pub mod markdown_toc;
pub mod memory_arbitrator;
mod memory_engine;
pub mod memory_jsonld;
mod memory_retrieval;
mod memory_summaries;
pub mod model_gateway;
pub mod model_governance;
pub mod models_api;
pub mod native_api;
mod native_runtime_adapter;
pub mod onboarding_contracts;
mod openapi_connector;
mod paperclip_import;
mod paperclip_parity;
pub mod paperclip_sync;
mod patch_registry;
mod pdf_text;
pub mod production_readiness;
mod promotion_gates;
mod promotion_registry;
pub mod provider_recovery;
mod python_ffi;
pub mod region_promotion_gate;
pub mod region_runtime;
pub mod replanner;
pub mod reputation;
pub mod review_annotation_store;
mod rlm_repl;
mod rlm_tools_bridge;
pub mod run_execution_events;
mod runtime_console;
pub mod runtime_daemons;
mod runtime_mesh;
mod runtime_policy;
mod runtime_policy_activation;
pub mod runtime_policy_apply;
mod runtime_policy_deltas;
mod scenario_lab;
pub mod schema_catalog;
pub mod searxng;
pub mod self_improvement;
mod sentinel;
mod separate_verifier;
mod snapshot_service;
mod spend;
mod store_promotion;
mod structured_runtime;
pub(crate) mod task_admission;
pub mod tenant;
mod tool_catalog;
pub mod tool_cycle_journal;
pub mod tool_cycle_resume;
pub mod trace2skill_bridge;
pub mod trace_router;
mod trace_skill_promotion;
pub mod trace_store;
mod traces;
mod trigger_delivery;
mod typed_combinator_controller;
pub mod validation_broker;
pub mod vcs_backend;
pub mod vcs_broker;
mod vcs_rewind;
pub mod vcs_workspace_ledger;
mod work_package_api;
pub mod work_package_governance;
pub mod work_packages;
pub mod worker_kill_switch;
pub mod worker_lane;
pub mod workflow_contract;
mod workflow_state;
mod workspace_catalog;
mod workspace_files;
pub mod workspace_hashline;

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
pub use spend::spawn_record_llm_spend;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use std::path::{Path as StdPath, PathBuf};
use uuid::Uuid;

use self::onboarding_contracts::{
    evaluate_gate_results, find_contract, load_contracts_hot, OnboardingGateResult,
};
use self::runtime_policy::{
    is_production_app_env, operator_worker_timeout_secs, shipping_verdict_present,
};
use self::typed_combinator_controller::apply_typed_combinator_controller;
use crate::console::ConsoleState;
use crate::personal::gateway::{Message, Platform};
use crate::personal::ops_config::{
    heartbeat_state_path, load_heartbeat_state, load_ops_config, resolve_ops_config_path,
    BudgetScope, Ticket,
};
use crate::personal::EnhancedPersonalAgent;
use crate::tools::company_os_tools::with_company_tool_scope;

/// Max size for `companies.context_markdown` (POST/PATCH body).
const MAX_COMPANY_CONTEXT_MARKDOWN_BYTES: usize = 512 * 1024;

/// Connect pool and run migrations when `HSM_COMPANY_OS_DATABASE_URL` is set and non-empty.
pub async fn connect_optional() -> anyhow::Result<Option<PgPool>> {
    let run_migrations = !matches!(
        std::env::var("HSM_COMPANY_OS_AUTO_MIGRATE")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    );
    connect_optional_with_migrations(run_migrations).await
}

/// Connect to Company OS Postgres and explicitly choose whether this process applies migrations.
pub async fn connect_optional_with_migrations(
    run_migrations: bool,
) -> anyhow::Result<Option<PgPool>> {
    connect_optional_with_options(run_migrations, None).await
}

/// Connect with the two connections SQLx migration locking/execution requires.
pub async fn connect_optional_for_migration() -> anyhow::Result<Option<PgPool>> {
    connect_optional_with_options(true, Some(2)).await
}

async fn connect_optional_with_options(
    run_migrations: bool,
    max_connections_override: Option<u32>,
) -> anyhow::Result<Option<PgPool>> {
    let Ok(url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") else {
        return Ok(None);
    };
    let url = url.trim();
    if url.is_empty() {
        return Ok(None);
    }
    // Reject non-Postgres URLs early — SQLite silently succeeds the connect call
    // but will fail on the first Postgres-specific query.
    anyhow::ensure!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "HSM_COMPANY_OS_DATABASE_URL must be a PostgreSQL URL (got: {}…). \
         For local dev use: postgres://postgres:postgres@localhost:5432/hsm",
        &url[..url.len().min(30)]
    );
    if is_production_app_env() && url.contains("sslmode=disable") {
        anyhow::bail!(
            "refusing to start: APP_ENV/RUST_ENV/HSM_ENV is production but \
             HSM_COMPANY_OS_DATABASE_URL contains sslmode=disable"
        );
    }
    let max_conns = max_connections_override.unwrap_or_else(|| {
        std::env::var("HSM_COMPANY_OS_DB_MAX_CONNECTIONS")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(20)
    });
    let pool = PgPoolOptions::new()
        .max_connections(max_conns)
        .connect(url)
        .await?;
    if run_migrations {
        sqlx::migrate!("./migrations").run(&pool).await?;
    }
    Ok(Some(pool))
}

/// Compatibility shim for binaries that boot Company OS and expect a background
/// Paperclip reconcile worker to exist.
pub fn start_paperclip_reconcile_worker(_state: ConsoleState) {
    // No-op for now; explicit sync endpoints remain the source of truth.
}

pub use daemon_scheduler::start_daemon_scheduler;
pub use execution_controller::start_execution_controller_supervisor;
pub(super) use http_api::{build_llm_vision_alignment_addon, derive_issue_key_prefix};
pub use http_api::{router, start_automation_worker, start_oauth_refresh_worker};
pub(super) use http_goals::compute_goal_ancestry_tx;
pub(super) use http_helpers::{bad_request, db_err, no_db, not_found, verify_company};
pub(super) use http_tasks::{
    next_task_display_number_tx, normalize_capability_refs, workspace_attachment_paths_json,
    TaskRow,
};
pub(super) use http_worker::{
    post_execute_task_worker, post_task_run_telemetry, ExecuteTaskWorkerBody, PostRunTelemetryBody,
};
