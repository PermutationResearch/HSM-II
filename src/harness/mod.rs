//! HarnessV1 — unified pause/resume substrate and observable turn lifecycle (incremental).
//!
//! Enable JSONL logging with:
//! - `HSM_HARNESS_LOG=/path/to/harness_events.jsonl`
//!
//! Optional:
//! - `HSM_HARNESS_TRACE_ID=...`
//! - `HSM_HARNESS_AGENT_ID=...`
//! - `HSM_HARNESS_CHECKPOINT_DIR=...`
//!
//! ## Long-horizon layers (phases 0–6)
//! - [`lh_contract`] — thread / lead–subagent envelope for gateways.
//! - [`context_tier`] — tiered context budgets (`HSM_CTX_*`).
//! - [`lh_trace`] — stable `tracing` span fields for collectors.
//! - [`thread_workspace`] — per-thread disk roots + tool path isolation (`HSM_THREAD_WORKSPACE`).
//! - [`docker_bash`] — **default** `docker run` for the `bash` tool when a thread workspace is active (`HSM_DOCKER_BASH=0` / `HSM_UNSAFE_HOST_BASH=1` to force host).
//! - [`posix_sandbox`] — optional Firejail / `unshare` wrapper for local bash (`HSM_BASH_ISOLATE`).
//! - [`coordinator`] — coordinator delegation tracing (`coordinator_step_span`, `HarnessRunEnvelope::subagent_delegate`).

pub mod adaptive_context;
mod agent_capabilities;
mod anti_sycophancy;
mod approval;
pub mod beads_ledger;
pub mod beads_viewer;
pub mod cache_aware_ordering;
pub mod calendar;
pub mod canary_detection;
mod cc_orchestrator;
pub mod communication_drafting;
pub mod context_repo;
mod context_tier;
mod control_plane;
pub mod coordinator;
pub mod correction_detection;
mod council_socratic;
pub mod data_comparison;
mod deeplink;
pub mod deontic_policies;
mod docker_bash;
pub(crate) mod macos_workspace_baseline;
pub mod document_creation;
pub mod easy_connectors;
pub mod email_management;
pub mod eval_grader;
mod events;
pub mod evidence_accumulation;
pub mod executable_memory;
pub mod experiment_gate;
pub mod external_integrations;
pub mod fluidvoice;
pub mod learning_extraction;
pub mod ledger;
mod lh_contract;
mod lh_trace;
pub mod memory_scoping;
mod migrations;
pub mod notebook_report;
pub(crate) mod owned_process;
pub mod permissions;
mod posix_sandbox;
pub mod proactive_clarification;
pub mod purity;
pub mod query_patterns;
mod redact;
pub mod result_verifier;
mod resume;
mod runtime;
pub mod runtime_baseline;
#[cfg(feature = "asupersync-runtime")]
mod runtime_candidate;
mod scheduler;
pub mod seb;
pub mod self_correction;
mod session_persist;
#[deprecated(
    note = "lexical harness hints are not a SQL AST and must not be used for authorization; governed PostgreSQL surfaces use parser-backed admission"
)]
pub mod sql_parser;
mod srt_sandbox;
pub mod step_counter;
mod store;
pub mod table_lineage;
pub mod table_understanding;
pub mod task_state_prompt;
mod thread_workspace;
pub mod tool_checkpoint;
pub mod tool_program;
pub mod types;
pub mod unified_memory;

pub use agent_capabilities::baseline_coding_agent_contract;
pub use anti_sycophancy::{
    run_anti_sycophancy_loop, sycophancy_heuristic, AntiSycophancyConfig, AntiSycophancyRoundLog,
    AntiSycophancyRunResult, CriticParse, CriticVerdict,
};
pub use approval::{ApprovalOutcome, ApprovalService, ApprovalStore, PendingApproval};
pub use beads_ledger::{
    bead_from_br_issue, Bead, BeadCreateParams, BeadState, BeadStats, BeadsLedger, ReadyWork,
};
pub use beads_viewer::{AgentBrief, BeadsViewer, GraphInsight, TriageRecommendation};
pub use cc_orchestrator::{
    CcAgentSlot, CcCrossReviewMode, CcDraft, CcOrchestrator, CcOrchestratorConfig, CcReview,
    CcRunResult, CcTask,
};
pub use context_repo::{
    default_manifest_for_session, repo_root_for_company_home, repo_root_for_thread,
    sanitize_session_key, ContextRepoManifest, CONTEXT_REPO_FORMAT_VERSION, INDEX_FILE,
    MANIFEST_FILE, NOTES_DIR, SNAPSHOTS_DIR, THREAD_REPO_DIR,
};
pub use context_tier::{ContextStreamKind, ContextTier, TierBudget, TierPolicy};
pub use control_plane::{ApprovalConfig, PluginConfig, ResumeConfig, RuntimeConfig};
pub use coordinator::coordinator_step_span;
pub use council_socratic::{
    run_council_socratic_with_anti_sycophancy, CouncilRoleTurn, CouncilSocraticResult,
};
pub use deeplink::{parse_hsm_deeplink, DeepLinkAction};
#[cfg(test)]
pub(crate) use docker_bash::with_docker_test_driver;
pub use docker_bash::{
    docker_bash_enabled, run_in_docker, run_in_docker_staged, PINNED_ALPINE_IMAGE,
};
pub use events::{HarnessEvent, TransitionParams};
pub use lh_contract::{
    HarnessRunEnvelope, LhActorRole, LhArtifactRef, LhContextScope, LhToolInvocationEnvelope,
    LhUploadRef, PrincipalRef, RunIdentity,
};
pub use lh_trace::{llm_chat_span, record_policy_result, tool_execution_span};
pub use migrations::{Migration, MigrationRunner};
pub(crate) use owned_process::{run_owned_command, OwnedProcessError, ProcessGroupGuard};
pub use posix_sandbox::{
    bash_host_isolate_from_env, build_seatbelt_profile, host_argv_command, host_bash_command,
    resolve_host_bash_isolate, BashHostIsolate,
};
pub use redact::redact_secrets;
pub use resume::ResumeSessionMap;
pub use runtime::HarnessRuntime;
pub use scheduler::Scheduler;
pub use session_persist::{append_session_event, load_recent_session_events, session_events_path};
pub use srt_sandbox::{
    check_srt_write_allowed, commit_bytes_via_srt, create_bytes_via_srt, run_srt_argv_blocking,
    run_srt_argv_bytes_blocking, run_srt_bash_blocking, srt_executable, srt_sandbox_enabled,
    srt_settings_value,
};
pub use store::HarnessStore;
pub use thread_workspace::{
    activate_thread_workspace, activate_thread_workspace_at, appliance_home, current_root,
    deactivate_thread_workspace, ensure_thread_workspace_on_disk, require_tool_workspace_root,
    resolve_tool_fs_path, sanitize_thread_id, thread_workspace_enabled, with_tool_workspace_root,
    workspace_dirs, HarnessTurnCleanup,
};
pub use tool_checkpoint::append_tool_checkpoint;
pub use types::{ErrorClass, HarnessState, HarnessStepKey, ResumeToken, TaskOutcome};

pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}
