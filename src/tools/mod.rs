//! Rust-Native Tool System for HSM-II
//!
//! Provides 60+ production-ready tools, competing with Hermes/OpenClaw:
//!
//! ## Web & Browser (9 tools)
//! - web_search - Search with multiple backends
//! - firecrawl_scrape - Firecrawl API (markdown/html; needs FIRECRAWL_API_KEY)
//! - browser_navigate, browser_wait, browser_click, browser_type, browser_screenshot
//! - browser_get_text, browser_close
//! - browser_webmcp_list_tools, browser_webmcp_call_tool
//! - browser_use_run (Browser Use provider bridge)
//!
//! ## File Operations (10 tools)
//! - read_file, write_file, edit_file, file_info
//! - list_directory, search_files
//! - archive_extract, archive_create
//! - file_view (deprecated alias for read_file)
//!
//! ## Shell & System (10 tools)
//! - bash - Execute shell commands
//! - system_info, env, process_list, disk_usage
//! - grep, find (file search)
//!
//! ## Git (11 tools)
//! - git_status, git_log, git_diff, git_add, git_commit
//! - git_push, git_pull, git_branch, git_checkout, git_clone
//! - git_fetch, git_merge, git_stash, git_reset, git_remote
//!
//! ## API & Data (14 tools)
//! - http_request, webhook_send
//! - json_parse, json_validate
//! - base64, url, markdown
//! - csv_parse, csv_generate
//!
//! ## Calculations (7 tools)
//! - calculator, convert, random
//! - hash, uuid, datetime
//!
//! ## Text Processing (10 tools)
//! - text_replace, text_split, text_join, text_case
//! - text_truncate, word_count, text_diff
//! - regex_extract, template
//!
//! All tools integrate with:
//! - CASS for skill learning
//! - Memory for experience recording
//! - Council for complex decisions

use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub mod bash_policy;
pub mod coding_primitives_tools;
pub mod connector_runtime;
pub(crate) mod file_revision;
pub mod file_tools;
pub mod harness_gate;
pub mod integrated_executor;
pub mod registry;
mod rtk_output;
pub mod scored_tool_router;
pub mod secret_scanner;
pub mod security;
pub mod shell_tools;
pub mod subprocess_env;
pub mod tool_permissions;
pub(crate) mod workspace_baseline;
pub use harness_gate::HarnessPolicyGate;
pub mod bundle;
pub use bundle::ToolBundle;
pub mod company_validation_tools;
pub mod company_web_extract;
pub mod company_work_package_tools;
pub mod compatibility_tools;
pub mod firecrawl_tool;
pub mod web_ingest;
pub mod web_run;
pub mod web_run_governed;
pub mod web_run_transport;
pub mod web_search;

// New comprehensive tool modules
pub mod agent_channel_tool;
#[cfg(feature = "agent-substrate")]
pub mod agent_substrate;
pub mod agent_tools_facade;
pub mod api_tools;
pub mod apple_container_tool;
pub mod background_job_tool;
pub mod browser_tools;
pub mod browser_use_tool;
pub mod calculation_tools;
/// Conversation-scoped durable memory reads.
pub mod chat_memory_tool;
pub mod descriptive_statistics_tool;
#[cfg(feature = "email-imap")]
pub mod email_tools;
pub mod git_tools;
pub mod github_app;
pub mod schema_catalog_tools;
pub mod system_tools;
pub mod text_tools;
pub mod world_tools;

pub use coding_primitives_tools::{
    CompanyUriResolveTool, DapBridgeRequestTool, EditPreviewCreateTool, EditResolveApplyTool,
    LspBridgeRequestTool, MemoryCheckpointActionTool, WorktreeSwarmPlanTool,
};
pub use company_validation_tools::{
    CompanyValidationClaimTool, CompanyValidationClaimsListTool, CompanyValidationCompleteTool,
    CompanyValidationFailTool, CompanyValidationHeartbeatTool,
};
pub use company_web_extract::CompanyWebExtractTool;
pub use company_work_package_tools::{
    CompanyContextCanvasBranchTool, CompanyDaemonInstallTool, CompanyDaemonValidateTool,
    CompanyDaemonWakeTool, CompanyHaloTraceReportTool, CompanyWorkflowCompileTool,
    CompanyWorkflowDoctorTool, CompanyWorkflowTriggerTool,
};
pub use compatibility_tools::{
    AskUserQuestionTool, GlobTool, PresentTool, ReadImageTool, TodoWriteTool, WebFetchTool,
};
pub use descriptive_statistics_tool::DescriptiveStatisticsTool;
pub use file_tools::{EditTool, ReadTool, WriteTool};
pub use firecrawl_tool::FirecrawlScrapeTool;
pub use integrated_executor::IntegratedToolExecutor;
pub use registry::ToolRegistry;
pub use scored_tool_router::{
    pick_tool_for_prompt, rank_tools_for_prompt, route_prompt_execute, ScoredRouteConfig,
    ScoredRouteError, ScoredRouteFailReason, ScoredTool,
};
pub use shell_tools::{BashTool, FindTool, GrepTool};
pub use tool_permissions::ToolPermissionContext;
pub use web_search::WebSearchTool;
pub use world_tools::{
    CompanyWorldCallTool, CompanyWorldHistoryTool, CompanyWorldInspectTool,
    CompanyWorldProposeTool, CompanyWorldRepairTool,
};

// Browser tools
pub use browser_tools::{
    BrowserClickTool, BrowserCloseTool, BrowserGetTextTool, BrowserNavigateTool,
    BrowserScreenshotTool, BrowserTypeTool, BrowserWaitTool, BrowserWebMcpCallTool,
    BrowserWebMcpListTools,
};
pub use browser_use_tool::BrowserUseRunTool;

// Git tools
pub use git_tools::{
    GitAddTool, GitBranchTool, GitCheckoutTool, GitCloneTool, GitCommitTool, GitDiffTool,
    GitLogTool, GitPullTool, GitPushTool, GitStatusTool,
};

// API tools
#[cfg(feature = "agent-substrate")]
pub use agent_substrate::CompanyAgentSubstrateTool;
pub use api_tools::{
    Base64Tool, CsvGenerateTool, CsvParseTool, HttpRequestTool, JsonParseTool, JsonValidateTool,
    MarkdownTool, UrlTool, WebhookSendTool,
};
pub use apple_container_tool::{AppleContainerProvider, AppleContainerSandboxExecTool};

// Calculation tools
pub use calculation_tools::{
    CalculatorTool, DateTimeTool, HashTool, RandomTool, UnitConversionTool, UuidTool,
};

// System tools
pub use system_tools::{
    ArchiveCreateTool, ArchiveExtractTool, DiskUsageTool, EnvironmentTool, FileInfoTool,
    ListDirectoryTool, ProcessListTool, ReadFileEnhancedTool, SearchFilesTool, SystemInfoTool,
};

// Text tools
pub use text_tools::{
    RegexExtractTool, TemplateTool, TextCaseTool, TextDiffTool, TextJoinTool, TextReplaceTool,
    TextSplitTool, TextTruncateTool, WordCountTool,
};

// Feature flag tools
pub mod flags_tools;
pub use flags_tools::{
    get_flag_tools, CheckFlagTool, CreateFlagTool, EmergencyRollbackTool, FlagStatsTool,
    UpdateRolloutTool,
};

// RLM tools
pub mod rlm_tool;
pub use rlm_tool::{RlmProcessTool, RlmTrajectoryTool};

/// HTTP MCP tools on the personal agent (plugin manifests + optional `tools/list`).
pub mod mcp_bridge;

/// Enterprise ops YAML: `read_operations`, `list_tickets` (personal agent home).
pub mod ops_tools;
pub use ops_tools::register_personal_ops_tools;

/// Pi-codemode-style multi-tool batch dispatch (registry-backed).
pub mod batch_tools;
pub use batch_tools::{ExecuteToolsBatchTool, EXECUTE_TOOLS_BATCH};

/// Terminal worker response tool.
pub mod finalize_tool;
pub use finalize_tool::FinalizeResponseTool;

/// Goal-graph tools: plans become ledger state (ATG decomposition lane).
pub mod company_goal_tools;
pub use company_goal_tools::CompanyPlanMaterializeTool;
/// Company OS human inbox + memory pool HTTP tools.
pub(crate) mod application_authority;
pub mod company_application;
pub mod company_belief_audit;
pub mod company_instance_tools;
mod company_os_command_tool;
pub mod company_os_tools;
pub mod company_papercut;
pub(crate) mod company_tool_http;
pub use company_instance_tools::{
    CompanyInstanceAlarmTool, CompanyInstanceEventsTool, CompanyInstanceJournalTool,
    CompanyInstanceSendTool,
};
pub mod decision_engine_tools;
pub use company_application::CompanyApplicationTool;
pub use company_belief_audit::CompanyBeliefAuditTool;
pub use company_os_command_tool::CompanyOsCommandTool;
pub use company_os_tools::{
    BaseLayerBrowserSessionTool, CompanyAgentMailAckTool, CompanyAgentMailInboxTool,
    CompanyAgentMailOverdueTool, CompanyAgentMailReadTool, CompanyAgentMailSendTool,
    CompanyAgentRunFeedbackTool, CompanyBeadsInsightTool, CompanyBrowserSnapshotCaptureTool,
    CompanyChatHistoryZoomTool, CompanyCreateTaskTool, CompanyDynamicWorkflowRunTool,
    CompanyIntegrationDiscoverTool, CompanyIntegrationImportTool, CompanyListTasksTool,
    CompanyMemoryAppendTool, CompanyMemoryConsolidateTool, CompanyMemoryIngestFileTool,
    CompanyMemoryIngestWebTool, CompanyMemoryListArtifactsTool, CompanyMemorySearchTool,
    CompanyOcrExtractTool, CompanyOperatingContextTool, CompanyPersonaSidecarStatusTool,
    CompanyPromoteFeedbackToTaskTool, CompanyRetrievalProgramRunTool, CompanyScenarioRunTool,
    CompanySensorParkRunTool, CompanySnapshotSessionRunTool, CompanyTaskRequiresHumanTool,
    CompanyToolCallTool, CompanyToolDescribeTool, CompanyToolDiscoverTool, CompanyToolsBatchTool,
    CompanyUpdateTaskTool, CompanyWebRunTool, CompanyWebSearchTool, CompanyWidebandSearchTool,
    CompanyWorkspaceSessionRunTool, WorkspaceColgrepTool,
};
pub use company_papercut::CompanyPapercutTool;

/// On-disk SKILL.md: `skills_list`, `skill_md_read` (shared catalog from personal agent).
pub mod skill_md_tools;
pub use skill_md_tools::register_skill_md_tools;

// MiroFish-inspired prediction tool
pub mod prediction_tool;
#[cfg(feature = "email-imap")]
pub use email_tools::{MaildirListTool, MaildirReadTool, ReadEmlTool};
pub use prediction_tool::PredictionTool;

/// Tool trait - all tools implement this
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    /// Tool name (used by LLM to call it)
    fn name(&self) -> &str;

    /// Tool description (shown to LLM)
    fn description(&self) -> &str;

    /// JSON schema for tool parameters
    fn parameters_schema(&self) -> Value;

    /// Canonical runtime policy metadata for this tool.
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::for_tool(self.name(), &self.parameters_schema())
    }

    /// Call-sensitive policy metadata. Tools whose operation family spans
    /// different effects override this; the registry remains the enforcement
    /// point and never accepts annotations from model arguments.
    fn annotations_for_call(&self, params: &Value) -> ToolAnnotations {
        ToolAnnotations::for_tool(self.name(), params)
    }

    /// Canonical, schema-rich description of this tool. Existing tools receive a
    /// backward-compatible descriptor without needing to change their implementation.
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor::new(
            self.name(),
            "1",
            self.description(),
            canonical_tool_input_schema(self.name(), self.parameters_schema()),
        )
        .with_annotations(self.annotations())
    }

    /// Execute the tool with given parameters
    async fn execute(&self, params: Value) -> ToolOutput;

    /// Execute with host-authenticated Company OS context. Existing tools keep
    /// their behavior through the default implementation; authority-sensitive
    /// tools override this and fail closed when the context is absent.
    async fn execute_with_context(
        &self,
        params: Value,
        _context: &ToolExecutionContext,
    ) -> ToolOutput {
        self.execute(params).await
    }
}

/// Host-only authority supplied by [`ToolRegistry`](crate::tools::ToolRegistry).
/// Fields are private so model-authored arguments and external tool callers
/// cannot manufacture Company OS ownership.
#[derive(Clone, Default)]
pub struct ToolExecutionContext {
    #[cfg(feature = "agent-substrate")]
    company_scope: Option<crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope>,
    #[cfg(feature = "agent-substrate")]
    call_id: Option<String>,
}

impl ToolExecutionContext {
    pub(crate) fn for_company_call(
        scope: crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope,
        call_id: impl Into<String>,
    ) -> Self {
        #[cfg(feature = "agent-substrate")]
        {
            Self {
                company_scope: Some(scope),
                call_id: Some(call_id.into()),
            }
        }
        #[cfg(not(feature = "agent-substrate"))]
        {
            let _ = (scope, call_id);
            Self {}
        }
    }

    #[cfg(feature = "agent-substrate")]
    pub(crate) fn company_scope(
        &self,
    ) -> Option<&crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope> {
        self.company_scope.as_ref()
    }

    #[cfg(feature = "agent-substrate")]
    pub(crate) fn call_id(&self) -> Option<&str> {
        self.call_id.as_deref()
    }
}

fn canonical_tool_input_schema(tool_name: &str, mut schema: Value) -> Value {
    if tool_name.eq_ignore_ascii_case("archive_create") {
        if let Some(files) = schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|properties| properties.get_mut("files"))
            .and_then(Value::as_object_mut)
        {
            files.remove("type");
            files.insert(
                "oneOf".into(),
                serde_json::json!([
                    {"type": "string", "minLength": 1},
                    {
                        "type": "array",
                        "minItems": 1,
                        "items": {"type": "string", "minLength": 1}
                    }
                ]),
            );
        }
    }
    schema
}

/// Governance and execution annotations projected with a tool descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAnnotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// Microcompaction declaration: `pinned`, `clearable`, `rerun`, or
    /// `from_receipt`. Host-only metadata, never serialized into descriptor
    /// projections, so client contracts and the prompt prefix are unchanged.
    #[serde(default, skip_serializing)]
    pub compaction: Option<String>,
}

impl ToolAnnotations {
    /// The `hsm-agent-tools` compaction declaration this annotation carries.
    pub fn tool_compaction(&self) -> Option<hsm_agent_tools::ToolCompaction> {
        match self.compaction.as_deref()? {
            "pinned" => Some(hsm_agent_tools::ToolCompaction::PINNED),
            "clearable" => Some(hsm_agent_tools::ToolCompaction {
                clearable: true,
                restore: hsm_agent_tools::RestorePolicy::None,
            }),
            "rerun" | "re_run" => Some(hsm_agent_tools::ToolCompaction::RERUNNABLE),
            "from_receipt" => Some(hsm_agent_tools::ToolCompaction::RECEIPTED),
            _ => None,
        }
    }

    /// Derive the policy metadata used by both descriptor projection and live
    /// registry enforcement. Unknown names fail closed as unclassified mutations.
    pub fn for_tool(tool_name: &str, params_or_schema: &Value) -> Self {
        let tool_name = company_os_run_capability::canonical_world_tool_name(tool_name);
        let is_schema = params_or_schema.get("type").and_then(Value::as_str) == Some("object")
            && params_or_schema
                .get("properties")
                .is_some_and(Value::is_object);
        let effect = canonical_tool_effect(tool_name, params_or_schema);
        let (safety, mut approval) = match effect {
            "read_only" => ("safe", "none"),
            "network_request" => ("external_read", "none"),
            "external_mutation" | "notification" => ("external_mutation", "runtime_policy"),
            "file_modification" | "database_mutation" => ("mutating", "runtime_policy"),
            "code_execution" => ("privileged", "runtime_policy"),
            _ => ("restricted", "denied"),
        };
        if tool_name.eq_ignore_ascii_case("env")
            && (is_schema || params_or_schema.get("set").is_some_and(Value::is_object))
        {
            approval = "required";
        }
        // Read-only tools are idempotent by contract: their stale outputs may
        // be cleared from context and re-run on demand. Everything else is
        // pinned so an effect's evidence is never dropped by microcompaction.
        // Original-output recall and exact semantic contracts retain their evidence.
        let compaction = if effect == "read_only"
            && !tool_name.eq_ignore_ascii_case("recall_tool_output")
            && !tool_name.eq_ignore_ascii_case("company_analytics_contract_get")
        {
            "rerun"
        } else {
            "pinned"
        };
        Self {
            safety: Some(safety.into()),
            effect: Some(effect.into()),
            permissions: canonical_tool_permissions(tool_name, effect)
                .into_iter()
                .map(str::to_string)
                .collect(),
            approval: Some(approval.into()),
            compaction: Some(compaction.into()),
        }
    }
}

fn canonical_tool_effect(tool_name: &str, params_or_schema: &Value) -> &'static str {
    let name = tool_name.to_ascii_lowercase();
    let is_schema = params_or_schema.get("type").and_then(Value::as_str) == Some("object")
        && params_or_schema
            .get("properties")
            .is_some_and(Value::is_object);
    match name.as_str() {
        "company_belief_audit" => match params_or_schema.get("action").and_then(Value::as_str) {
            Some("read") if !is_schema => "network_request",
            _ => "external_mutation",
        },
        "read"
        | "recall_tool_output"
        | "read_file"
        | "file_view"
        | "file_info"
        | "list_directory"
        | "ls"
        | "grep"
        | "find"
        | "glob"
        | "search_files"
        | "git_status"
        | "git_log"
        | "git_diff"
        | "calculator"
        | "descriptive_statistics"
        | "convert"
        | "random"
        | "json_parse"
        | "json_validate"
        | "base64"
        | "url"
        | "markdown"
        | "csv_parse"
        | "csv_generate"
        | "text_replace"
        | "text_split"
        | "text_join"
        | "text_case"
        | "text_truncate"
        | "word_count"
        | "text_diff"
        | "regex_extract"
        | "template"
        | "hash"
        | "uuid"
        | "datetime"
        | "system_info"
        | "disk_usage"
        | "process_list"
        | "rlm_trajectory"
        | "predict"
        | "read_eml"
        | "maildir_list"
        | "maildir_read"
        | "skills_list"
        | "skill_md_read"
        | "skill_resource_read"
        | "read_operations"
        | "list_tickets"
        | "finalize_response"
        | "present"
        | "worktree_swarm_plan"
        | "edit_preview_create"
        | "check_feature_flag"
        | "get_flag_stats"
        | "company_uri_resolve"
        | "company_beads_insight"
        | "company_persona_sidecar_status"
        | "company_daemon_validate"
        | "company_workflow_compile"
        | "company_workflow_doctor"
        | "company_os_application_inspect"
        | "company_memory_search"
        | "company_memory_list_artifacts"
        | "company_operating_context"
        | "company_list_tasks"
        | "company_agent_mail_inbox"
        | "company_agent_mail_read"
        | "company_agent_mail_overdue"
        | "company_instance_events"
        | "company_instance_journal"
        | "company_chat_history_zoom"
        | "company_tool_discover"
        | "company_tool_describe"
        | "company_schema_catalog"
        | "company_schema_search"
        | "company_schema_describe"
        | "company_analytics_contract_get"
        | "company_sql_query"
        | "company_schema_evolution"
        | "company_validation_claims_list"
        | "company_world_inspect"
        | "company_world_history"
        | "chat_zoom"
        | "chat_date"
        // Compute-only: returns a DecisionProof with proposed, unexecuted actions.
        | "company_decision_solve" => "read_only",
        "env" => {
            if is_schema || params_or_schema.get("set").is_some_and(Value::is_object) {
                "file_modification"
            } else {
                "read_only"
            }
        }
        "company_agent_mail_send" | "company_agent_mail_ack" | "agent_channel" => {
            "database_mutation"
        }
        // The send writes a channel message and wake, or records an approval
        // request / outbox row; an email still needs a person's decision on
        // the server and is transmitted by the external mail worker.
        "company_instance_send" | "company_instance_alarm" => "database_mutation",
        // Typed registry operations run on the Company OS host through the
        // command ledger; their declared side effects range up to external
        // systems, so the tool is classified at that ceiling.
        "company_os_command" => "external_mutation",
        "company_agent_substrate" => {
            if is_schema {
                return "external_mutation";
            }
            match params_or_schema
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "status" | "read" => "network_request",
                "process" => match params_or_schema
                    .get("process_action")
                    .and_then(Value::as_str)
                    .unwrap_or("status")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "status" | "logs" => "network_request",
                    _ => "external_mutation",
                },
                _ => "external_mutation",
            }
        }
        "write" | "write_file" | "edit" | "edit_file" | "archive_create" | "archive_extract"
        | "git_add" | "git_commit" | "git_checkout" | "git_merge" | "git_reset" | "git_stash"
        | "git_branch" | "git_clone" | "git_pull" | "edit_resolve_apply" => "file_modification",
        "bash"
        | "exec"
        | "rlm_process"
        | "execute_tools_batch"
        | "execute_plan"
        | "dap_bridge_request"
        | "lsp_bridge_request"
        | "company_sandbox_exec"
        | "workspace_colgrep"
        | "company_ocr_extract"
        | "read_image" => "code_execution",
        "http" | "fetch" | "curl" | "http_request" => {
            if is_schema {
                return "external_mutation";
            }
            let method = params_or_schema
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_ascii_uppercase();
            if matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS") {
                "network_request"
            } else {
                "external_mutation"
            }
        }
        "webhook_send"
        | "git_push"
        | "browser_use_run"
        | "browser_click"
        | "browser_type"
        | "browser_webmcp_call_tool" =>
        {
            "external_mutation"
        }
        "web_search"
        | "firecrawl_scrape"
        | "company_web_search"
        | "company_web_run"
        | "company_web_extract"
        | "web_fetch"
        | "company_integration_discover"
        | "company_wideband_search"
        | "browser_navigate"
        | "browser_screenshot"
        | "browser_get_text"
        | "browser_wait"
        | "browser_close"
        | "browser_webmcp_list_tools" => "network_request",
        "company_create_task"
        | "company_analytics_compile"
        | "company_delegate_subagent"
        | "company_update_task"
        | "company_os_application"
        | "company_memory_append"
        | "company_memory_consolidate"
        | "company_papercut"
        | "company_run_feedback_append"
        | "company_promote_feedback_to_task"
        | "company_task_requires_human"
        | "company_memory_ingest_file"
        | "company_memory_ingest_web"
        | "company_scenario_run"
        | "company_integration_import"
        | "company_daemon_install"
        | "company_daemon_wake"
        | "company_workflow_trigger"
        | "company_halo_trace_report"
        | "company_context_canvas_branch"
        | "company_plan_materialize"
        | "todo_write"
        | "ask_user_question"
        | "company_tool_call"
        | "company_tools_batch"
        | "baselayer_browser_session"
        | "company_retrieval_program_run"
        | "company_snapshot_session_run"
        | "company_workspace_session_run"
        | "company_dynamic_workflow_run"
        | "company_browser_snapshot_capture"
        | "create_feature_flag"
        | "update_flag_rollout"
        | "emergency_rollback"
        | "memory_checkpoint_action"
        | "company_validation_claim"
        | "company_validation_heartbeat"
        | "company_validation_complete"
        | "company_validation_fail"
        // Living world: a proposal and a repair record a version row; a call may
        // write world state. Accepting a definition is a human-only route.
        | "company_world_propose"
        | "company_world_repair"
        | "company_world_call"
        // Parks the caller's OWN run on a sensor predicate. It writes
        // agent_runs.status and a run_wait_conditions row, so it is a database
        // mutation; the route it posts to resolves the acting agent from the
        // verified principal and refuses any run the caller does not own.
        | "company_sensor_park_run" => "database_mutation",
        _ => "unclassified_mutation",
    }
}

fn canonical_tool_permissions(tool_name: &str, effect: &str) -> Vec<&'static str> {
    let name = tool_name.to_ascii_lowercase();
    match effect {
        "network_request" => vec!["network:read"],
        "external_mutation" | "notification" => match name.as_str() {
            "git_push" => vec!["filesystem:read", "subprocess:execute", "network:write"],
            _ => vec!["network:write"],
        },
        "code_execution" => vec!["subprocess:execute"],
        "file_modification" => match name.as_str() {
            "git_clone" | "git_pull" => vec!["filesystem:write", "network:write"],
            _ => vec!["filesystem:write"],
        },
        "database_mutation" => vec!["database:write"],
        "read_only" => match name.as_str() {
            "read"
            | "read_file"
            | "file_view"
            | "file_info"
            | "list_directory"
            | "ls"
            | "grep"
            | "find"
            | "glob"
            | "search_files"
            | "git_status"
            | "git_log"
            | "git_diff"
            | "read_eml"
            | "maildir_list"
            | "maildir_read"
            | "skill_md_read"
            | "skill_resource_read"
            | "worktree_swarm_plan"
            | "edit_preview_create"
            | "read_operations"
            | "list_tickets"
            | "skills_list" => {
                vec!["filesystem:read"]
            }
            "present" => vec!["filesystem:read"],
            "company_beads_insight"
            | "company_persona_sidecar_status"
            | "company_daemon_validate"
            | "company_workflow_compile"
            | "company_workflow_doctor"
            | "company_memory_search"
            | "company_memory_list_artifacts"
            | "company_operating_context"
            | "company_list_tasks"
            | "company_agent_mail_inbox"
            | "company_agent_mail_read"
            | "company_agent_mail_overdue"
            | "company_instance_events"
            | "company_instance_journal"
            | "company_chat_history_zoom"
            | "company_tool_discover"
            | "company_tool_describe"
            | "company_schema_catalog"
            | "company_schema_search"
            | "company_schema_describe"
            | "company_analytics_contract_get"
            | "company_sql_query"
            | "recall_tool_output"
            | "company_schema_evolution" => vec!["database:read"],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// One canonical definition from which registry, MCP, OpenAPI, CLI, and skill
/// projections can be generated.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolDescriptor {
    pub name: String,
    pub version: String,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Option<Value>,
    pub annotations: ToolAnnotations,
    pub examples: Vec<Value>,
    pub instructions: Option<String>,
    pub suggested_actions: Vec<String>,
}

impl ToolDescriptor {
    pub fn new(
        name: impl Into<String>,
        version: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            description: description.into(),
            input_schema,
            output_schema: None,
            annotations: ToolAnnotations::default(),
            examples: Vec::new(),
            instructions: None,
            suggested_actions: Vec::new(),
        }
    }

    pub fn with_output_schema(mut self, schema: Value) -> Self {
        self.output_schema = Some(schema);
        self
    }

    pub fn with_annotations(mut self, annotations: ToolAnnotations) -> Self {
        self.annotations = annotations;
        self
    }

    pub fn with_examples(mut self, examples: Vec<Value>) -> Self {
        self.examples = examples;
        self
    }

    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.instructions = Some(instructions.into());
        self
    }

    pub fn with_suggested_actions(mut self, actions: Vec<String>) -> Self {
        self.suggested_actions = actions;
        self
    }

    pub fn descriptor_hash(&self) -> String {
        let hash_input = serde_json::json!({
            "name": self.name,
            "version": self.version,
            "description": self.description,
            "input_schema": self.input_schema,
            "output_schema": self.output_schema,
            "annotations": self.annotations,
            "examples": self.examples,
            "instructions": self.instructions,
            "suggested_actions": self.suggested_actions,
        });
        let canonical = canonicalize_json(&hash_input);
        let bytes = serde_json::to_vec(&canonical).expect("tool descriptor is JSON serializable");
        format!("{:x}", Sha256::digest(bytes))
    }
}

impl Serialize for ToolDescriptor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("ToolDescriptor", 10)?;
        state.serialize_field("name", &self.name)?;
        state.serialize_field("version", &self.version)?;
        state.serialize_field("description", &self.description)?;
        state.serialize_field("input_schema", &self.input_schema)?;
        state.serialize_field("output_schema", &self.output_schema)?;
        state.serialize_field("annotations", &self.annotations)?;
        state.serialize_field("examples", &self.examples)?;
        state.serialize_field("instructions", &self.instructions)?;
        state.serialize_field("suggested_actions", &self.suggested_actions)?;
        state.serialize_field("descriptor_hash", &self.descriptor_hash())?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for ToolDescriptor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct WireDescriptor {
            name: String,
            version: String,
            description: String,
            input_schema: Value,
            #[serde(default)]
            output_schema: Option<Value>,
            #[serde(default)]
            annotations: ToolAnnotations,
            #[serde(default)]
            examples: Vec<Value>,
            #[serde(default)]
            instructions: Option<String>,
            #[serde(default)]
            suggested_actions: Vec<String>,
            #[serde(default, rename = "descriptor_hash")]
            _supplied_hash: Option<String>,
        }
        let wire = WireDescriptor::deserialize(deserializer)?;
        Ok(Self {
            name: wire.name,
            version: wire.version,
            description: wire.description,
            input_schema: wire.input_schema,
            output_schema: wire.output_schema,
            annotations: wire.annotations,
            examples: wire.examples,
            instructions: wire.instructions,
            suggested_actions: wire.suggested_actions,
        })
    }
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonicalize_json(&object[key])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

/// Output from a tool execution
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolOutput {
    pub success: bool,
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    pub error: Option<String>,
    pub metadata: Option<Value>,
}

impl ToolOutput {
    pub fn success(result: impl Into<String>) -> Self {
        Self {
            success: true,
            result: result.into(),
            data: None,
            error: None,
            metadata: None,
        }
    }

    pub fn error(error: impl Into<String>) -> Self {
        Self {
            success: false,
            result: String::new(),
            data: None,
            error: Some(error.into()),
            metadata: None,
        }
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// `(success, message)` for runtime telemetry and trace capture.
    /// Bash may set `success: true` on the ToolOutput while embedding a non-zero `exit_code` in metadata.
    pub fn completion_telemetry(&self) -> (bool, String) {
        if !self.success {
            let message = self
                .error
                .as_deref()
                .unwrap_or("tool failed")
                .chars()
                .take(800)
                .collect();
            return (false, message);
        }
        if let Some(code) = self
            .metadata
            .as_ref()
            .and_then(|m| m.get("exit_code"))
            .and_then(|v| v.as_i64())
        {
            if code != 0 {
                let snippet: String = self.result.chars().take(800).collect();
                return (false, snippet);
            }
        }
        if self.result.contains("Command failed (exit code") {
            let snippet: String = self.result.chars().take(800).collect();
            return (false, snippet);
        }
        (true, "tool completed".to_string())
    }
}

/// A tool call from the LLM
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub parameters: Value,
    pub call_id: String,
    /// Optional long-horizon harness envelope (gateway / lead–subagent contract).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_run: Option<crate::harness::HarnessRunEnvelope>,
    /// Optional idempotency key for dedupe / audit (gap 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl Default for ToolCall {
    fn default() -> Self {
        Self {
            name: String::new(),
            parameters: Value::Null,
            call_id: String::new(),
            harness_run: None,
            idempotency_key: None,
        }
    }
}

/// Result of a tool execution with call info
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCallResult {
    pub call: ToolCall,
    pub output: ToolOutput,
    pub duration_ms: u64,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// Tool execution context passed to all tools
#[derive(Clone, Debug)]
pub struct ToolContext {
    pub working_dir: std::path::PathBuf,
    pub agent_name: String,
    pub coherence: f64,
    pub session_id: String,
}

impl Default for ToolContext {
    fn default() -> Self {
        Self {
            working_dir: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            agent_name: "HSM-II".to_string(),
            coherence: 1.0,
            session_id: uuid::Uuid::new_v4().to_string(),
        }
    }
}

/// Helper to create JSON schema for a tool
pub fn object_schema(properties: Vec<(&str, &str, bool)>) -> Value {
    let mut props = serde_json::Map::new();
    let mut required = Vec::new();

    for (name, description, is_required) in properties {
        props.insert(
            name.to_string(),
            serde_json::json!({
                "type": "string",
                "description": description
            }),
        );
        if is_required {
            required.push(name.to_string());
        }
    }

    serde_json::json!({
        "type": "object",
        "properties": props,
        "required": required
    })
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "descriptor tests stay beside schema construction while registry assembly follows"
)]
mod descriptor_tests {
    use super::*;
    use serde_json::json;

    struct LegacyTool;

    #[test]
    fn world_broker_alias_annotations_preserve_canonical_effect_and_permissions() {
        for (canonical, alias) in [
            ("company_world_propose", "company_os_world_propose"),
            ("company_world_history", "company_os_world_history"),
            ("company_world_repair", "company_os_world_repair"),
            ("company_world_call", "company_os_world_call"),
            ("company_world_inspect", "company_os_world_inspect"),
        ] {
            let expected = ToolAnnotations::for_tool(canonical, &json!({}));
            let actual = ToolAnnotations::for_tool(alias, &json!({}));
            assert_eq!(actual.effect, expected.effect, "effect differs for {alias}");
            assert_eq!(
                actual.permissions, expected.permissions,
                "permissions differ for {alias}"
            );
            assert_eq!(
                actual.approval, expected.approval,
                "approval differs for {alias}"
            );
        }
        assert_eq!(
            ToolAnnotations::for_tool("company_os_world_accept", &json!({}))
                .effect
                .as_deref(),
            Some("unclassified_mutation")
        );
    }

    #[test]
    fn failed_tool_telemetry_is_bounded() {
        let output = ToolOutput::error("x".repeat(1_200));
        let (success, message) = output.completion_telemetry();

        assert!(!success);
        assert_eq!(message.chars().count(), 800);
    }

    #[test]
    fn harness_constitution_model_visible_tool_cap_is_a_hard_ceiling() {
        assert_eq!(normalize_model_visible_tool_cap(None, 24), 24);
        assert_eq!(normalize_model_visible_tool_cap(Some(0), 24), 24);
        assert_eq!(normalize_model_visible_tool_cap(Some(39), 24), 39);
        assert_eq!(normalize_model_visible_tool_cap(Some(40), 24), 40);
        assert_eq!(normalize_model_visible_tool_cap(Some(47), 24), 40);
        assert_eq!(normalize_model_visible_tool_cap(None, 80), 40);
    }

    #[async_trait::async_trait]
    impl Tool for LegacyTool {
        fn name(&self) -> &str {
            "legacy"
        }

        fn description(&self) -> &str {
            "legacy tool"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object", "properties": {"value": {"type": "string"}}})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::success("ok")
        }
    }

    #[test]
    fn legacy_tool_gets_a_stable_default_descriptor() {
        let first = LegacyTool.descriptor();
        let second = LegacyTool.descriptor();

        assert_eq!(first.name, "legacy");
        assert_eq!(first.version, "1");
        assert_eq!(first.description, "legacy tool");
        assert_eq!(first.input_schema, LegacyTool.parameters_schema());
        assert_eq!(first.output_schema, None);
        assert_eq!(first.descriptor_hash(), second.descriptor_hash());
        assert_eq!(first.descriptor_hash().len(), 64);
    }

    #[test]
    fn archive_create_descriptor_accepts_string_or_string_array_sources() {
        let descriptor = ArchiveCreateTool::new().descriptor();
        let files = &descriptor.input_schema["properties"]["files"];
        let alternatives = files["oneOf"]
            .as_array()
            .expect("archive_create.files must advertise both supported representations");

        assert!(alternatives.iter().any(|schema| schema["type"] == "string"));
        assert!(alternatives
            .iter()
            .any(|schema| { schema["type"] == "array" && schema["items"]["type"] == "string" }));
    }

    #[test]
    fn descriptor_hash_is_independent_of_json_object_key_order() {
        let left = ToolDescriptor::new(
            "ordered",
            "1",
            "hash test",
            json!({"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "number"}}}),
        );
        let right = ToolDescriptor::new(
            "ordered",
            "1",
            "hash test",
            json!({"properties": {"b": {"type": "number"}, "a": {"type": "string"}}, "type": "object"}),
        );

        assert_eq!(left.descriptor_hash(), right.descriptor_hash());
    }

    #[test]
    fn tool_output_can_carry_structured_data_without_losing_text() {
        let output = ToolOutput::success("human readable")
            .with_data(json!({"customer_id": 42}))
            .with_metadata(json!({"source": "test"}));

        assert!(output.success);
        assert_eq!(output.result, "human readable");
        assert_eq!(output.data, Some(json!({"customer_id": 42})));
        assert_eq!(output.metadata, Some(json!({"source": "test"})));
    }

    #[test]
    fn production_tool_descriptor_has_canonical_runtime_policy_annotations() {
        let bash = BashTool::new().descriptor();
        assert_eq!(bash.annotations.effect.as_deref(), Some("code_execution"));
        assert_eq!(bash.annotations.approval.as_deref(), Some("runtime_policy"));
        assert!(bash
            .annotations
            .permissions
            .contains(&"subprocess:execute".into()));

        let read = ReadTool::new().descriptor();
        assert_eq!(read.annotations.effect.as_deref(), Some("read_only"));
        assert_eq!(read.annotations.approval.as_deref(), Some("none"));

        let plan = CompanyPlanMaterializeTool::new().descriptor();
        assert_eq!(
            plan.annotations.effect.as_deref(),
            Some("database_mutation"),
            "materializing a goal and task DAG must pass mutation policy"
        );
        assert_eq!(plan.annotations.approval.as_deref(), Some("runtime_policy"));
    }

    #[test]
    fn company_os_annotations_distinguish_real_mutations_from_reads() {
        for name in [
            "company_create_task",
            "company_analytics_compile",
            "company_delegate_subagent",
            "company_update_task",
            "company_memory_append",
            "company_memory_consolidate",
            "company_papercut",
            "company_run_feedback_append",
            "company_promote_feedback_to_task",
            "company_task_requires_human",
            "company_dynamic_workflow_run",
            "company_snapshot_session_run",
            "company_agent_mail_send",
            "company_agent_mail_ack",
            "company_instance_send",
            "company_instance_alarm",
            "company_world_propose",
            "company_world_repair",
            "company_world_call",
        ] {
            assert_eq!(
                ToolAnnotations::for_tool(name, &json!({}))
                    .effect
                    .as_deref(),
                Some("database_mutation"),
                "{name} must use mutation controls"
            );
        }

        for name in [
            "company_memory_search",
            "company_memory_list_artifacts",
            "company_list_tasks",
            "company_agent_mail_inbox",
            "company_agent_mail_read",
            "company_agent_mail_overdue",
            "company_instance_events",
            "company_instance_journal",
            "company_chat_history_zoom",
            "company_persona_sidecar_status",
            "company_tool_discover",
            "company_tool_describe",
            "company_schema_search",
            "company_sql_query",
            "company_world_inspect",
            "company_world_history",
            "skills_list",
            "skill_md_read",
            "skill_resource_read",
            "read_operations",
            "list_tickets",
        ] {
            assert_eq!(
                ToolAnnotations::for_tool(name, &json!({}))
                    .effect
                    .as_deref(),
                Some("read_only"),
                "{name} must retain read-only concurrency and retry policy"
            );
        }

        assert_eq!(
            ToolAnnotations::for_tool("company_future_unknown_action", &json!({}))
                .effect
                .as_deref(),
            Some("unclassified_mutation")
        );
        assert_eq!(
            ToolAnnotations::for_tool("company_future_email_action", &json!({}))
                .effect
                .as_deref(),
            Some("unclassified_mutation")
        );
    }

    #[test]
    fn annotations_distinguish_external_reads_from_external_side_effects() {
        assert_eq!(
            ToolAnnotations::for_tool("http_request", &json!({"method": "GET"}))
                .effect
                .as_deref(),
            Some("network_request")
        );
        assert_eq!(
            ToolAnnotations::for_tool("company_web_run", &json!({}))
                .effect
                .as_deref(),
            Some("network_request")
        );
        for (name, params) in [
            ("http_request", json!({"method": "POST"})),
            ("http_request", json!({"method": "DELETE"})),
            ("webhook_send", json!({})),
            ("git_push", json!({})),
            ("browser_click", json!({})),
            ("browser_type", json!({})),
        ] {
            assert_eq!(
                ToolAnnotations::for_tool(name, &params).effect.as_deref(),
                Some("external_mutation"),
                "{name} {params} must use mutation controls"
            );
        }
    }

    #[test]
    fn environment_annotations_are_parameter_sensitive_and_require_approval_for_set() {
        for params in [json!({"get": "PATH"}), json!({"list": true})] {
            let annotations = ToolAnnotations::for_tool("env", &params);
            assert_eq!(annotations.effect.as_deref(), Some("read_only"));
            assert_eq!(annotations.approval.as_deref(), Some("none"));
        }

        let set = ToolAnnotations::for_tool(
            "env",
            &json!({"set": {"HSM_REGISTRY_TEST_SECRET": "sensitive"}}),
        );
        assert_eq!(set.effect.as_deref(), Some("file_modification"));
        assert_eq!(set.approval.as_deref(), Some("required"));
        assert_eq!(set.permissions, vec!["filesystem:write"]);
    }

    #[test]
    fn parameter_sensitive_static_descriptors_conservatively_expose_authority() {
        let http = ToolAnnotations::for_tool(
            "http_request",
            &json!({
                "type": "object",
                "properties": {"method": {"type": "string"}}
            }),
        );
        assert_eq!(http.effect.as_deref(), Some("external_mutation"));
        assert_eq!(http.approval.as_deref(), Some("runtime_policy"));
        assert!(http.permissions.contains(&"network:write".into()));

        let env = ToolAnnotations::for_tool(
            "env",
            &json!({
                "type": "object",
                "properties": {"get": {"type": "string"}, "set": {"type": "object"}}
            }),
        );
        assert_eq!(env.effect.as_deref(), Some("file_modification"));
        assert_eq!(env.approval.as_deref(), Some("required"));
        assert!(env.permissions.contains(&"filesystem:write".into()));
    }

    #[test]
    fn default_annotations_grant_only_the_minimum_declared_capability() {
        assert_eq!(
            ToolAnnotations::for_tool("read", &json!({})).permissions,
            vec!["filesystem:read"]
        );
        assert_eq!(
            ToolAnnotations::for_tool("company_list_tasks", &json!({})).permissions,
            vec!["database:read"]
        );
        assert_eq!(
            ToolAnnotations::for_tool("http_request", &json!({"method": "GET"})).permissions,
            vec!["network:read"]
        );
        assert_eq!(
            ToolAnnotations::for_tool("http_request", &json!({"method": "POST"})).permissions,
            vec!["network:write"]
        );
        assert_eq!(
            ToolAnnotations::for_tool("git_push", &json!({})).permissions,
            vec!["filesystem:read", "subprocess:execute", "network:write"]
        );
        assert!(ToolAnnotations::for_tool("calculator", &json!({}))
            .permissions
            .is_empty());
    }

    #[test]
    fn every_registered_production_tool_has_an_explicit_effect() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        register_all_tools(&mut registry);
        let mut unclassified: Vec<String> = registry
            .get_schemas()
            .into_iter()
            .filter(|schema| schema["function"]["annotations"]["effect"] == "unclassified_mutation")
            .filter_map(|schema| schema["function"]["name"].as_str().map(str::to_string))
            .collect();
        unclassified.sort();

        assert!(
            unclassified.is_empty(),
            "registered tools missing explicit effects: {unclassified:?}"
        );
    }

    #[test]
    fn descriptor_hash_accessor_tracks_public_field_mutation() {
        let mut descriptor = LegacyTool.descriptor();
        let before = descriptor.descriptor_hash();
        descriptor.description = "changed description".into();

        assert_ne!(descriptor.descriptor_hash(), before);
    }

    #[test]
    fn descriptor_deserialization_does_not_trust_a_supplied_hash() {
        let descriptor = LegacyTool.descriptor();
        let mut encoded = serde_json::to_value(&descriptor).expect("serialize descriptor");
        encoded["descriptor_hash"] = json!("forged");

        let decoded: ToolDescriptor =
            serde_json::from_value(encoded).expect("deserialize descriptor");
        assert_ne!(decoded.descriptor_hash(), "forged");
        assert_eq!(
            serde_json::to_value(&decoded).unwrap()["descriptor_hash"],
            decoded.descriptor_hash()
        );
    }

    #[test]
    fn legacy_tool_output_json_deserializes_without_structured_data() {
        let output: ToolOutput = serde_json::from_value(json!({
            "success": true,
            "result": "legacy",
            "error": null,
            "metadata": null
        }))
        .expect("legacy output remains compatible");

        assert_eq!(output.data, None);
        assert!(serde_json::to_value(output).unwrap().get("data").is_none());
    }
}

/// Register all 60+ tools with the standard workspace implementations.
pub fn register_all_tools(registry: &mut ToolRegistry) {
    register_all_tools_with_file_tools(
        registry,
        std::sync::Arc::new(ReadTool),
        std::sync::Arc::new(WriteTool),
        std::sync::Arc::new(EditTool),
    );
}

/// Register all 60+ tools in a registry using the supplied workspace tools.
pub(crate) fn register_all_tools_with_file_tools(
    registry: &mut ToolRegistry,
    read: std::sync::Arc<dyn Tool>,
    write: std::sync::Arc<dyn Tool>,
    edit: std::sync::Arc<dyn Tool>,
) {
    use std::sync::Arc;

    // Core tools
    registry.register(Arc::new(WebSearchTool::new()));
    registry.register(Arc::new(FirecrawlScrapeTool::new()));
    registry.register(Arc::new(CompanyWebExtractTool::new()));
    registry.register(Arc::new(WebFetchTool::new()));
    registry.register(read);
    registry.register(write);
    registry.register(edit);
    registry.register(Arc::new(BashTool));
    registry.register(Arc::new(AppleContainerSandboxExecTool::new()));
    #[cfg(feature = "agent-substrate")]
    registry.register(Arc::new(CompanyAgentSubstrateTool::new()));
    registry.register(Arc::new(GrepTool));
    registry.register(Arc::new(FindTool));
    registry.register(Arc::new(GlobTool::new()));
    registry.register(Arc::new(PresentTool::new()));
    registry.register(Arc::new(ExecuteToolsBatchTool::new()));
    registry.register(Arc::new(FinalizeResponseTool::new()));
    // Coding-agent primitives: company_uri_resolve, lsp_bridge_request,
    // dap_bridge_request, worktree_swarm_plan, edit_preview_create,
    // edit_resolve_apply, memory_checkpoint_action. Hash policy uses
    // expected_sha256 and rejects stale edit anchor drift; previews remain
    // preview_only_until_edit_resolve_apply_receives_matching_expected_sha256.
    registry.register(Arc::new(CompanyUriResolveTool::new()));
    registry.register(Arc::new(LspBridgeRequestTool::new()));
    registry.register(Arc::new(DapBridgeRequestTool::new()));
    registry.register(Arc::new(WorktreeSwarmPlanTool::new()));
    registry.register(Arc::new(EditPreviewCreateTool::new()));
    registry.register(Arc::new(EditResolveApplyTool::new()));
    registry.register(Arc::new(MemoryCheckpointActionTool::new()));

    // Browser tools
    registry.register(Arc::new(BrowserNavigateTool::new()));
    registry.register(Arc::new(BrowserWaitTool::new()));
    registry.register(Arc::new(BrowserClickTool::new()));
    registry.register(Arc::new(BrowserTypeTool::new()));
    registry.register(Arc::new(BrowserScreenshotTool::new()));
    registry.register(Arc::new(BrowserGetTextTool::new()));
    registry.register(Arc::new(BrowserCloseTool::new()));
    registry.register(Arc::new(BrowserWebMcpListTools::new()));
    registry.register(Arc::new(BrowserWebMcpCallTool::new()));
    registry.register(Arc::new(BrowserUseRunTool::new()));

    // Git tools
    registry.register(Arc::new(GitStatusTool::new()));
    registry.register(Arc::new(GitLogTool::new()));
    registry.register(Arc::new(GitDiffTool::new()));
    registry.register(Arc::new(GitAddTool::new()));
    registry.register(Arc::new(GitCommitTool::new()));
    registry.register(Arc::new(GitPushTool::new()));
    registry.register(Arc::new(GitPullTool::new()));
    registry.register(Arc::new(GitBranchTool::new()));
    registry.register(Arc::new(GitCheckoutTool::new()));
    registry.register(Arc::new(GitCloneTool::new()));

    // API tools
    registry.register(Arc::new(HttpRequestTool::new()));
    registry.register(Arc::new(AskUserQuestionTool::new()));
    registry.register(Arc::new(CompanyTaskRequiresHumanTool::new()));
    registry.register(Arc::new(CompanyToolDiscoverTool::new()));
    registry.register(Arc::new(CompanyIntegrationDiscoverTool::new()));
    registry.register(Arc::new(CompanyIntegrationImportTool::new()));
    registry.register(Arc::new(CompanyBeadsInsightTool::new()));
    registry.register(Arc::new(CompanyDaemonValidateTool::new()));
    registry.register(Arc::new(CompanyDaemonInstallTool::new()));
    registry.register(Arc::new(CompanyDaemonWakeTool::new()));
    registry.register(Arc::new(CompanyWorkflowCompileTool::new()));
    registry.register(Arc::new(CompanyWorkflowDoctorTool::new()));
    registry.register(Arc::new(CompanyWorkflowTriggerTool::new()));
    registry.register(Arc::new(CompanyHaloTraceReportTool::new()));
    registry.register(Arc::new(CompanyContextCanvasBranchTool::new()));
    registry.register(Arc::new(CompanyPlanMaterializeTool::new()));
    registry.register(Arc::new(TodoWriteTool::new()));
    // Plugin-ring tools are HTTP clients of their family's routes and register
    // only with the family, so a core-only composition never advertises a tool
    // whose endpoint it does not serve (docs/company-os/PLUGIN_RING.md).
    #[cfg(feature = "execution-lanes")]
    {
        registry.register(Arc::new(CompanyValidationClaimTool::new()));
        registry.register(Arc::new(CompanyValidationHeartbeatTool::new()));
        registry.register(Arc::new(CompanyValidationCompleteTool::new()));
        registry.register(Arc::new(CompanyValidationFailTool::new()));
        registry.register(Arc::new(CompanyValidationClaimsListTool::new()));
    }
    #[cfg(feature = "living-world")]
    {
        registry.register(Arc::new(CompanyWorldInspectTool::new()));
        registry.register(Arc::new(CompanyWorldHistoryTool::new()));
        registry.register(Arc::new(CompanyWorldProposeTool::new()));
        registry.register(Arc::new(CompanyWorldRepairTool::new()));
        registry.register(Arc::new(CompanyWorldCallTool::new()));
    }
    registry.register(Arc::new(CompanyToolDescribeTool::new()));
    registry.register(Arc::new(CompanyToolCallTool::new()));
    registry.register(Arc::new(CompanyToolsBatchTool::new()));
    registry.register(Arc::new(BaseLayerBrowserSessionTool::new()));
    registry.register(Arc::new(
        schema_catalog_tools::CompanySchemaCatalogTool::new(),
    ));
    registry.register(Arc::new(
        schema_catalog_tools::CompanySchemaSearchTool::new(),
    ));
    registry.register(Arc::new(
        schema_catalog_tools::CompanySchemaDescribeTool::new(),
    ));
    registry.register(Arc::new(schema_catalog_tools::CompanySqlQueryTool::new()));
    registry.register(Arc::new(
        schema_catalog_tools::CompanyAnalyticsContractGetTool::new(),
    ));
    registry.register(Arc::new(
        schema_catalog_tools::CompanyAnalyticsCompileTool::new(),
    ));
    registry.register(Arc::new(
        schema_catalog_tools::CompanySchemaEvolutionTool::new(),
    ));
    registry.register(Arc::new(CompanyMemorySearchTool::new()));
    registry.register(Arc::new(CompanyMemoryAppendTool::new()));
    registry.register(Arc::new(CompanyMemoryConsolidateTool::new()));
    registry.register(Arc::new(CompanyMemoryIngestFileTool::new()));
    registry.register(Arc::new(CompanyMemoryIngestWebTool::new()));
    registry.register(Arc::new(CompanyMemoryListArtifactsTool::new()));
    registry.register(Arc::new(CompanyPersonaSidecarStatusTool::new()));
    registry.register(Arc::new(WorkspaceColgrepTool::new()));
    registry.register(Arc::new(CompanyRetrievalProgramRunTool::new()));
    registry.register(Arc::new(CompanySnapshotSessionRunTool::new()));
    registry.register(Arc::new(CompanyWorkspaceSessionRunTool::new()));
    registry.register(Arc::new(CompanyDynamicWorkflowRunTool::new()));
    #[cfg(feature = "scenario-lab")]
    registry.register(Arc::new(CompanyScenarioRunTool::new()));
    #[cfg(feature = "scenario-lab")]
    registry.register(Arc::new(CompanyBeliefAuditTool::new()));
    registry.register(Arc::new(
        decision_engine_tools::CompanyDecisionSolveTool::new(),
    ));
    registry.register(Arc::new(CompanyWidebandSearchTool::new()));
    registry.register(Arc::new(CompanyOcrExtractTool::new()));
    registry.register(Arc::new(ReadImageTool::new()));
    registry.register(Arc::new(CompanyBrowserSnapshotCaptureTool::new()));
    registry.register(Arc::new(CompanyWebSearchTool::new()));
    #[cfg(feature = "desktop-control")]
    registry.register(Arc::new(CompanyWebRunTool::new()));
    registry.register(Arc::new(CompanyApplicationTool::inspect()));
    registry.register(Arc::new(CompanyApplicationTool::mutate()));
    registry.register(Arc::new(CompanyPapercutTool::new()));
    registry.register(Arc::new(CompanyOsCommandTool::new()));
    registry.register(Arc::new(CompanyAgentRunFeedbackTool::new()));
    registry.register(Arc::new(CompanyPromoteFeedbackToTaskTool::new()));
    registry.register(Arc::new(CompanyCreateTaskTool::new()));
    registry.register(Arc::new(
        company_os_tools::CompanyDelegateSubagentTool::new(),
    ));
    registry.register(Arc::new(CompanySensorParkRunTool::new()));
    registry.register(Arc::new(CompanyUpdateTaskTool::new()));
    registry.register(Arc::new(CompanyOperatingContextTool::new()));
    registry.register(Arc::new(CompanyListTasksTool::new()));
    registry.register(Arc::new(CompanyAgentMailInboxTool::new()));
    registry.register(Arc::new(CompanyAgentMailReadTool::new()));
    registry.register(Arc::new(CompanyAgentMailSendTool::new()));
    registry.register(Arc::new(CompanyAgentMailAckTool::new()));
    registry.register(Arc::new(CompanyAgentMailOverdueTool::new()));
    registry.register(Arc::new(CompanyInstanceSendTool::new()));
    registry.register(Arc::new(CompanyInstanceAlarmTool::new()));
    registry.register(Arc::new(CompanyInstanceEventsTool::new()));
    registry.register(Arc::new(CompanyInstanceJournalTool::new()));
    registry.register(Arc::new(CompanyChatHistoryZoomTool::new()));
    registry.register(Arc::new(WebhookSendTool::new()));
    registry.register(Arc::new(JsonParseTool::new()));
    registry.register(Arc::new(JsonValidateTool::new()));
    registry.register(Arc::new(Base64Tool::new()));
    registry.register(Arc::new(UrlTool::new()));
    registry.register(Arc::new(MarkdownTool::new()));
    registry.register(Arc::new(CsvParseTool::new()));
    registry.register(Arc::new(CsvGenerateTool::new()));

    // Calculation tools
    registry.register(Arc::new(CalculatorTool::new()));
    registry.register(Arc::new(DescriptiveStatisticsTool::new()));
    registry.register(Arc::new(UnitConversionTool::new()));
    registry.register(Arc::new(RandomTool::new()));
    registry.register(Arc::new(HashTool::new()));
    registry.register(Arc::new(UuidTool::new()));
    registry.register(Arc::new(DateTimeTool::new()));

    // System tools
    registry.register(Arc::new(SystemInfoTool::new()));
    registry.register(Arc::new(EnvironmentTool::new()));
    registry.register(Arc::new(ProcessListTool::new()));
    registry.register(Arc::new(DiskUsageTool::new()));
    registry.register(Arc::new(FileInfoTool::new()));
    registry.register(Arc::new(ListDirectoryTool::new()));
    registry.register(Arc::new(ReadFileEnhancedTool::new()));
    registry.register(Arc::new(SearchFilesTool::new()));
    registry.register(Arc::new(ArchiveExtractTool::new()));
    registry.register(Arc::new(ArchiveCreateTool::new()));

    // Text tools
    registry.register(Arc::new(TextReplaceTool::new()));
    registry.register(Arc::new(TextSplitTool::new()));
    registry.register(Arc::new(TextJoinTool::new()));
    registry.register(Arc::new(TextCaseTool::new()));
    registry.register(Arc::new(TextTruncateTool::new()));
    registry.register(Arc::new(WordCountTool::new()));
    registry.register(Arc::new(TextDiffTool::new()));
    registry.register(Arc::new(RegexExtractTool::new()));
    registry.register(Arc::new(TemplateTool::new()));

    // RLM tools
    registry.register(Arc::new(RlmProcessTool::new()));
    registry.register(Arc::new(RlmTrajectoryTool::new()));

    // MiroFish-inspired prediction tool
    registry.register(Arc::new(PredictionTool::new()));

    // Email: .eml + Maildir (attachments / paperclip inventory)
    #[cfg(feature = "email-imap")]
    {
        registry.register(Arc::new(ReadEmlTool::new()));
        registry.register(Arc::new(MaildirListTool::new()));
        registry.register(Arc::new(MaildirReadTool::new()));
    }
}
/// Constitutional ceiling for tools disclosed to one model invocation.
///
/// The internal registry may remain larger so models can discover capabilities
/// progressively, but no prompt, schema bundle, or model-facing bridge may
/// hand more than this many tools to a model at once.
pub const MAX_MODEL_VISIBLE_TOOLS: usize = hsm_agent_tools::MAX_MODEL_VISIBLE_TOOLS;

pub fn normalize_model_visible_tool_cap(requested: Option<usize>, default: usize) -> usize {
    requested
        .filter(|count| *count > 0)
        .unwrap_or(default)
        .min(MAX_MODEL_VISIBLE_TOOLS)
}

pub fn model_visible_tool_cap_from_env(default: usize) -> usize {
    normalize_model_visible_tool_cap(
        std::env::var("HSM_TOOL_PROMPT_CAP")
            .ok()
            .and_then(|value| value.parse().ok()),
        default,
    )
}
