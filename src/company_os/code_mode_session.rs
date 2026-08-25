//! Production code-mode session composition — beads
//! `hsm-nanocodex-governed-code-mode-b5l` (host wiring) and
//! `hsm-nanocodex-mcp-tool-search-ls8` (deferred-MCP prompt surface).
//!
//! One constructor composes the governed pieces an embedder needs so no
//! caller hand-wires them inconsistently:
//!
//! - [`HttpCodeModeTransport`] — the sandboxed executor host. Opening it
//!   already fails closed unless the executor attests an ENFORCED sandbox,
//!   so a session can never exist over raw unsandboxed execution.
//! - [`AdmittedToolsPolicy`] — deny-by-default nested-call gate: a cell may
//!   call `tool_search`, deferred `mcp__` names (whose activation and
//!   transport gates are enforced downstream by the driver), and exactly the
//!   admitted registry tools. Everything else is refused by name.
//! - [`GovernanceDispatchReceipts`] — durable per-dispatch evidence; the
//!   driver refuses admission when a receipt cannot persist.
//! - [`load_mcp_servers_from_env`] + [`spawn_discovery`] — configured MCP
//!   servers remain dormant until the first valid, admitted `tool_search`
//!   while the model's prompt carries only the compact trio (`exec`, `wait`,
//!   `tool_search`): the Phase 6 prompt-size win. No configuration means an
//!   empty discovery that refuses every `mcp__` call, never a silent fallback.

use std::sync::Arc;
use std::time::Duration;

use hsm_agent_tools::{ToolDefinition, Tools};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::code_mode_driver::{CodeModeDriver, CodeModeOutcome};
use super::code_mode_receipts::GovernanceDispatchReceipts;
use super::code_mode_transport::HttpCodeModeTransport;
use super::mcp_discovery::McpDiscovery;
use super::mcp_transport::{load_mcp_servers_from_env, spawn_discovery};

/// Deny-by-default nested-call policy over an explicit admitted-tool set.
pub struct AdmittedToolsPolicy {
    admitted: std::collections::HashSet<String>,
}

impl AdmittedToolsPolicy {
    /// Admits exactly the given registry's tools (plus the built-in
    /// `tool_search` and the deferred `mcp__` namespace, which have their own
    /// downstream activation/transport gates).
    #[must_use]
    pub fn for_registry(tools: &Tools) -> Self {
        Self {
            admitted: tools
                .definitions()
                .into_iter()
                .map(|definition| definition.name)
                .collect(),
        }
    }

    fn registry_decision(&self, tool_name: &str) -> hsm_agent_tools::ToolPolicyDecision {
        if tool_name == hsm_agent_tools::tool_search::TOOL_SEARCH_NAME
            || tool_name.starts_with("mcp__")
            || self.admitted.contains(tool_name)
        {
            hsm_agent_tools::ToolPolicyDecision::allow(
                "company_os.code_mode_registry",
                "nested_tool_in_admitted_registry",
                "the nested tool is present in the admitted Code Mode registry",
            )
        } else {
            hsm_agent_tools::ToolPolicyDecision::deny(
                "company_os.code_mode_registry",
                "nested_tool_not_in_admitted_registry",
                "the nested tool is absent from the admitted Code Mode registry",
            )
        }
    }
}

impl hsm_agent_tools::code_mode::NestedCallPolicy for AdmittedToolsPolicy {
    fn authorize(&self, tool_name: &str, input: &Value) -> Result<(), String> {
        let decision = self.decide(tool_name, input);
        if decision.is_executable() {
            Ok(())
        } else {
            Err(decision
                .decisive_evidence()
                .first()
                .map(|evidence| evidence.detail.clone())
                .unwrap_or_else(|| "nested tool policy refused execution".to_owned()))
        }
    }

    fn decide(&self, tool_name: &str, input: &Value) -> hsm_agent_tools::ToolPolicyDecision {
        let pre_write =
            match super::pre_write_guardrails::validate_active_tool_pre_write(tool_name, input) {
                Ok(()) => hsm_agent_tools::ToolPolicyDecision::allow(
                    "company_os.pre_write_guardrails",
                    "pre_write_guard_satisfied",
                    "the sealed pre-write guard admitted this exact current file state",
                ),
                Err(reason) => hsm_agent_tools::ToolPolicyDecision::deny(
                    "company_os.pre_write_guardrails",
                    "pre_write_guard_refused",
                    reason,
                ),
            };
        hsm_agent_tools::ToolPolicyDecision::compose(
            super::model_gateway::active_tool_policy_decision(tool_name)
                .into_iter()
                .chain([self.registry_decision(tool_name), pre_write]),
        )
    }
}

/// A live governed code-mode session over the sandboxed executor.
pub struct GovernedCodeModeSession {
    driver: CodeModeDriver<HttpCodeModeTransport, AdmittedToolsPolicy>,
    sources: Vec<(String, Option<String>)>,
}

impl GovernedCodeModeSession {
    /// Opens the sandboxed executor session, stores dormant MCP discovery
    /// configuration from `HSM_MCP_SERVERS` (if configured), and composes the
    /// driver. MCP transports are not started by construction.
    ///
    /// # Errors
    ///
    /// Executor/sandbox refusals and malformed MCP configuration (a bad
    /// configuration is an error, never a silent empty catalog).
    pub async fn start(
        pool: PgPool,
        company_id: Uuid,
        workspace_root: &str,
        tools: Arc<Tools>,
    ) -> Result<Self, String> {
        let pilot_enabled = super::env_flags::code_mode_pilot_enabled_for(&company_id.to_string());
        Self::start_with_pilot(pool, company_id, workspace_root, tools, pilot_enabled).await
    }

    /// [`Self::start`] with the pilot decision supplied rather than read from
    /// the environment.
    ///
    /// Split for the same reason `env_flags::code_mode_pilot_decision` is: a
    /// test that flips `HSM_CODE_MODE_COMPANIES` has to `setenv`, which races
    /// every other thread in the process and aborts the run. Taking the
    /// decision as an argument lets the composition be tested on both sides of
    /// the gate without touching process state.
    ///
    /// # Errors
    ///
    /// See [`Self::start`].
    pub(crate) async fn start_with_pilot(
        pool: PgPool,
        company_id: Uuid,
        workspace_root: &str,
        tools: Arc<Tools>,
        pilot_enabled: bool,
    ) -> Result<Self, String> {
        // Pilot gate (bead `hsm-nanocodex-mcp-tool-search-ls8`, decision
        // 2026-07-25): approved as an embedder/library capability plus one
        // flagged company on macOS for measurement — explicitly NOT a general
        // worker backend. Checked before any I/O so a non-pilot company cannot
        // even open an executor session.
        if !pilot_enabled {
            return Err(format!(
                "governed code mode is a scoped measurement pilot: company {company_id} is not \
                 listed in HSM_CODE_MODE_COMPANIES, or this host has no enforced kernel sandbox \
                 (non-macOS is fail-closed until the Landlock/seccomp launcher lands)"
            ));
        }
        let (discovery, sources) = configured_discovery()?;
        let transport = HttpCodeModeTransport::open(workspace_root).await?;
        let policy = AdmittedToolsPolicy::for_registry(&tools);
        let session_id = transport.session_id().to_owned();
        let receipts = Arc::new(GovernanceDispatchReceipts::new(pool, company_id));
        Ok(Self {
            driver: CodeModeDriver::new(transport, policy, tools, discovery, session_id, receipts),
            sources,
        })
    }

    /// The compact prompt surface — `exec`, `wait`, and `tool_search` with
    /// the configured server listing — regardless of how many deferred tools
    /// the configured MCP servers carry.
    #[must_use]
    pub fn initial_definitions(&self) -> Vec<ToolDefinition> {
        self.driver.initial_definitions(&self.sources)
    }

    /// Definitions a `tool_search` has activated, for prompt updates.
    #[must_use]
    pub fn activated_definitions(&self) -> Vec<ToolDefinition> {
        self.driver.activated_definitions()
    }

    /// Runs one `exec` cell to terminal, yield, or the yield deadline.
    pub async fn exec(&mut self, source: &str) -> CodeModeOutcome {
        self.driver.exec(source).await
    }

    /// Drives one `wait` call against the parked cell.
    pub async fn wait(&mut self, arguments_json: &str) -> CodeModeOutcome {
        self.driver.wait(arguments_json).await
    }

    /// Read-only transport diagnostics (sandbox attestation, evidence).
    #[must_use]
    pub fn transport(&self) -> &HttpCodeModeTransport {
        self.driver.transport()
    }
}

/// Discovery from `HSM_MCP_SERVERS`, or an explicitly empty catalog when no
/// servers are configured.
fn configured_discovery() -> Result<(Arc<McpDiscovery>, Vec<(String, Option<String>)>), String> {
    match load_mcp_servers_from_env()? {
        Some(config) => {
            let sources = config.set.tool_search_sources();
            Ok((spawn_discovery(&config), sources))
        }
        None => Ok((McpDiscovery::new(0, Duration::ZERO), Vec::new())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_agent_tools::code_mode::NestedCallPolicy;
    use hsm_agent_tools::{Tool, ToolContext, ToolExecution, ToolInput};
    use serde_json::json;

    struct NamedTool(&'static str);

    #[async_trait::async_trait]
    impl Tool for NamedTool {
        fn name(&self) -> &str {
            self.0
        }
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::function(self.0, "test tool", json!({"type": "object"}))
        }
        async fn execute(&self, _input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
            ToolExecution::text("ok")
        }
    }

    #[test]
    fn the_policy_is_deny_by_default_over_the_admitted_registry() {
        let tools = Tools::builder()
            .tool(NamedTool("read"))
            .build()
            .expect("registry");
        let policy = AdmittedToolsPolicy::for_registry(&tools);
        assert!(policy.authorize("read", &json!({})).is_ok());
        assert!(policy.authorize("tool_search", &json!({})).is_ok());
        assert!(
            policy
                .authorize("mcp__drive__files_search", &json!({}))
                .is_ok(),
            "mcp names pass the policy; activation and transport gates are downstream"
        );
        assert!(policy.authorize("bash", &json!({})).is_err());
        assert!(policy.authorize("write", &json!({})).is_err());
    }

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Code Mode Session Co', '/tmp/code-mode-session', '{}')
               RETURNING id"#,
        )
        .bind(format!("code-mode-session-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_non_pilot_company_is_refused_before_any_executor_io(pool: PgPool) {
        // The refusal must be the pilot's, not a transport error: if the gate
        // ran after `HttpCodeModeTransport::open`, a reachable executor would
        // hand back a session and a dead one would report a connection
        // failure. Either way the message below would not mention the pilot.
        let company_id = company(&pool).await;
        let tools = Arc::new(
            Tools::builder()
                .tool(NamedTool("read"))
                .build()
                .expect("registry"),
        );
        // `GovernedCodeModeSession` owns a live transport and is deliberately
        // not `Debug`, so unwrap the error by matching rather than `expect_err`.
        let Err(error) = GovernedCodeModeSession::start_with_pilot(
            pool.clone(),
            company_id,
            "/tmp",
            tools,
            false,
        )
        .await
        else {
            panic!("a non-pilot company must be refused");
        };
        assert!(
            error.contains("measurement pilot"),
            "expected the pilot refusal, got: {error}"
        );
        // Nothing was recorded, because nothing was dispatched.
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
             WHERE company_id = $1 AND action = 'code_mode_dispatch'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(receipts, 0);
    }

    /// The composed session over a real executor and a real database: the
    /// prompt stays compact, a cell's nested tool call runs, and the dispatch
    /// leaves durable governance evidence.
    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "requires HSM_CODE_MODE_LIVE_E2E=1 and a running executor"]
    async fn the_pilot_session_composes_over_a_live_executor_and_persists_receipts(pool: PgPool) {
        assert_eq!(
            std::env::var("HSM_CODE_MODE_LIVE_E2E").as_deref(),
            Ok("1"),
            "live probe must be explicitly enabled"
        );
        let company_id = company(&pool).await;
        let tools = Arc::new(
            Tools::builder()
                .tool(NamedTool("read"))
                .build()
                .expect("registry"),
        );
        let mut session = GovernedCodeModeSession::start_with_pilot(
            pool.clone(),
            company_id,
            std::env::current_dir()
                .expect("current directory")
                .to_str()
                .expect("utf-8 workspace"),
            tools,
            true,
        )
        .await
        .expect("pilot session over the live executor");

        // The Phase 6 win, asserted at the composition level: however many
        // tools the registry and configured MCP servers carry, the model's
        // opening prompt sees only the compact trio.
        let names: Vec<String> = session
            .initial_definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect();
        assert_eq!(
            names,
            vec!["exec", "wait", "tool_search"],
            "compact surface"
        );

        let outcome = session
            .exec(
                r#"await tools.tool_search({query: "read test tool", limit: 1});
const r = await tools.read({path: "probe"});
text(r.bytes);"#,
            )
            .await;
        assert!(outcome.success, "{}", outcome.output);

        // The DB half: a nested dispatch is durable evidence, not just an
        // in-memory counter.
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
             WHERE company_id = $1 AND action = 'code_mode_dispatch'
               AND subject_type = 'code_mode_cell'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert!(receipts >= 1, "the dispatch must persist a receipt");
    }

    #[test]
    fn missing_configuration_yields_an_explicitly_empty_discovery() {
        // HSM_MCP_SERVERS is not set in the test environment.
        assert!(
            std::env::var("HSM_MCP_SERVERS").is_err(),
            "test precondition"
        );
        let (discovery, sources) = configured_discovery().expect("empty configuration is valid");
        assert_eq!(discovery.pending_servers(), 0);
        assert!(sources.is_empty());
        assert!(discovery.caller_for("anything").is_none());
    }
}
