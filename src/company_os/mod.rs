//! Company OS API — PostgreSQL-backed **operational graph** per `company_id` (companies, goals, tasks,
//! memory, spend, workforce, `llm-context`, governance events, etc.).
//!
//! **Product contract:** this store is the canonical world model for a company; optional global
//! `/api/paperclip/*` is demo/experiment — do not treat it as a second source of truth in UIs.
//! See `docs/company-os/world-model-and-intelligence.md`.
//!
//! Enable with `HSM_COMPANY_OS_DATABASE_URL=postgres://...`. Migrations in `migrations/` run on startup.

mod agent_runs;
mod agent_runtime;
mod agents;
pub mod board;
mod bundle;
pub mod canonical_promotion;
mod company_memory;
mod company_memory_hybrid;
mod company_ralph;
mod connectors;
mod context_policy;
mod context_repo;
pub mod credential_service;
pub mod daemon_auth;
pub mod dead_star;
mod eval_harness;
mod eval_packs;
pub mod execution_controller;
pub mod execution_log;
mod executor_bridge;
mod hitl_scheduler;
mod http_api;
pub mod identity;
pub mod intelligence_signals;
pub mod markdown_toc;
mod memory_engine;
pub mod memory_jsonld;
mod memory_retrieval;
mod memory_summaries;
pub mod model_gateway;
pub mod models_api;
pub mod onboarding_contracts;
mod openapi_connector;
mod paperclip_import;
pub mod paperclip_sync;
mod patch_registry;
mod promotion_gates;
mod rlm_repl;
mod rlm_tools_bridge;
pub mod runtime_daemons;
mod runtime_policy;
pub mod self_improvement;
mod sentinel;
mod separate_verifier;
mod spend;
mod store_promotion;
pub mod tenant;
mod tool_catalog;
pub mod trace_store;
mod traces;
mod trigger_delivery;
mod typed_combinator_controller;
pub mod workflow_contract;
mod workflow_state;
mod workspace_catalog;
mod workspace_files;

use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::sse::{Event, KeepAlive, Sse},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
pub use bundle::{export_bundle, import_bundle as run_import_bundle, CompanyBundle, ImportRequest};
use chrono::{Datelike, Utc};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
pub use spend::spawn_record_llm_spend;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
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
use crate::tools::company_os_tools::CompanyToolScopeGuard;

/// Max size for `companies.context_markdown` (POST/PATCH body).
const MAX_COMPANY_CONTEXT_MARKDOWN_BYTES: usize = 512 * 1024;

/// Connect pool and run migrations when `HSM_COMPANY_OS_DATABASE_URL` is set and non-empty.
pub async fn connect_optional() -> anyhow::Result<Option<PgPool>> {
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
    let max_conns = std::env::var("HSM_COMPANY_OS_DB_MAX_CONNECTIONS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(20);
    let pool = PgPoolOptions::new()
        .max_connections(max_conns)
        .connect(url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(Some(pool))
}

/// Compatibility shim for binaries that boot Company OS and expect a background
/// Paperclip reconcile worker to exist.
pub fn start_paperclip_reconcile_worker(_state: ConsoleState) {
    // No-op for now; explicit sync endpoints remain the source of truth.
}

pub(super) use http_api::{
    build_llm_vision_alignment_addon, compute_goal_ancestry_tx, derive_issue_key_prefix,
    next_task_display_number_tx, no_db, normalize_capability_refs, post_execute_task_worker,
    post_task_run_telemetry, workspace_attachment_paths_json, ExecuteTaskWorkerBody,
    PostRunTelemetryBody, TaskRow,
};
pub use http_api::{router, start_automation_worker, start_oauth_refresh_worker};
