//! Apple Container-backed sandbox execution for Company OS.
//!
//! Enabled with `HSM_SANDBOX_PROVIDER=apple_container`. The tool deliberately
//! refuses to run when another provider is selected so risky work does not
//! silently fall back to the host filesystem.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use tokio::process::Command;

use super::{Tool, ToolOutput};

const DEFAULT_IMAGE: &str = crate::harness::PINNED_ALPINE_IMAGE;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 15 * 60 * 1000;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// Operator switch for container egress. A caller may ask for `network`, but
/// only the operator can grant it: unless this is set to `allow`, every run
/// gets `--network none --no-dns` and a request for network is refused.
pub const NETWORK_POLICY_ENV: &str = "HSM_APPLE_CONTAINER_NETWORK";

fn operator_allows_network(lookup: impl Fn(&str) -> Option<String>) -> bool {
    lookup(NETWORK_POLICY_ENV).is_some_and(|value| value.trim().eq_ignore_ascii_case("allow"))
}

#[derive(Clone, Debug)]
pub struct AppleContainerProvider {
    container_bin: String,
}

#[derive(Clone, Debug)]
struct SandboxExecRequest {
    image: String,
    argv: Vec<String>,
    env: BTreeMap<String, String>,
    timeout_ms: u64,
    max_output_bytes: usize,
    network: bool,
    read_only: bool,
    task_id: Option<String>,
    agent_id: Option<String>,
}

impl AppleContainerProvider {
    pub fn from_env() -> Self {
        Self {
            container_bin: std::env::var("HSM_APPLE_CONTAINER_BIN")
                .unwrap_or_else(|_| "container".to_string()),
        }
    }

    pub fn selected_from_env() -> bool {
        std::env::var("HSM_SANDBOX_PROVIDER")
            .map(|v| v.trim().eq_ignore_ascii_case("apple_container"))
            .unwrap_or(false)
    }

    pub fn active_sandboxes_command(&self) -> Command {
        let mut cmd = Command::new(&self.container_bin);
        cmd.args(["list", "--format", "json"]);
        cmd
    }

    async fn execute(&self, req: SandboxExecRequest) -> ToolOutput {
        if !Self::selected_from_env() {
            return ToolOutput::error(
                "Apple Container sandbox disabled; set HSM_SANDBOX_PROVIDER=apple_container",
            )
            .with_metadata(json!({
                "sandbox_provider": "apple_container",
                "selected": false,
            }));
        }
        self.execute_admitted(req).await
    }

    async fn execute_admitted(&self, req: SandboxExecRequest) -> ToolOutput {
        let temp = match tempfile::Builder::new()
            .prefix("hsm-apple-container-")
            .tempdir()
        {
            Ok(dir) => dir,
            Err(e) => return ToolOutput::error(format!("failed to create temp workspace: {e}")),
        };
        let workspace = temp.path().to_path_buf();
        let mount_arg = format!("type=bind,source={},target=/workspace", workspace.display());

        let mut cmd = Command::new(&self.container_bin);
        cmd.arg("run")
            .arg("--rm")
            .arg("--workdir")
            .arg("/workspace")
            .arg("--mount")
            .arg(mount_arg);

        if req.read_only {
            cmd.arg("--read-only");
        }

        if req.network {
            cmd.args(["--network", "default"]);
        } else {
            cmd.args(["--network", "none"]).arg("--no-dns");
        }

        for (key, value) in &req.env {
            cmd.arg("--env").arg(format!("{key}={value}"));
        }

        cmd.arg(&req.image);
        for arg in &req.argv {
            cmd.arg(arg);
        }

        let started_at = chrono::Utc::now();
        let timeout = std::time::Duration::from_millis(req.timeout_ms);
        let (stdout, stderr, exit_code) =
            match crate::harness::run_owned_command(cmd, timeout, req.max_output_bytes).await {
                Ok(output) => output,
                Err(error) => {
                    let message = match error {
                        crate::harness::OwnedProcessError::TimedOut => format!(
                            "Apple Container sandbox timed out after {} ms",
                            req.timeout_ms
                        ),
                        crate::harness::OwnedProcessError::Cancelled => {
                            "Apple Container sandbox cancelled".to_string()
                        }
                        other => format!("Apple Container sandbox execution failed: {other}"),
                    };
                    return ToolOutput::error(message).with_metadata(json!({
                        "sandbox_provider": "apple_container",
                        "image": req.image,
                        "task_id": req.task_id,
                        "agent_id": req.agent_id,
                        "timeout_ms": req.timeout_ms,
                        "workspace": workspace,
                        "process_tree_owned": true,
                    }));
                }
            };

        let truncated = stdout.len().saturating_add(stderr.len()) >= req.max_output_bytes;
        let mut result = stdout;
        if !stderr.is_empty() {
            if !result.is_empty() {
                result.push_str("\n\nstderr:\n");
            }
            result.push_str(&stderr);
        };

        ToolOutput::success(result).with_metadata(json!({
            "sandbox_provider": "apple_container",
            "image": req.image,
            "task_id": req.task_id,
            "agent_id": req.agent_id,
            "exit_code": exit_code,
            "network": req.network,
            "read_only": req.read_only,
            "timeout_ms": req.timeout_ms,
            "max_output_bytes": req.max_output_bytes,
            "output_truncated": truncated,
            "process_tree_owned": true,
            "workspace": workspace,
            "started_at": started_at.to_rfc3339(),
            "finished_at": chrono::Utc::now().to_rfc3339(),
        }))
    }
}

pub struct AppleContainerSandboxExecTool {
    provider: AppleContainerProvider,
}

impl AppleContainerSandboxExecTool {
    pub fn new() -> Self {
        Self {
            provider: AppleContainerProvider::from_env(),
        }
    }
}

impl Default for AppleContainerSandboxExecTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for AppleContainerSandboxExecTool {
    fn name(&self) -> &str {
        "company_sandbox_exec"
    }

    fn description(&self) -> &str {
        "Run a command inside Apple Container with a mounted temporary /workspace, env allowlist, timeout, bounded output, and optional network isolation. Requires HSM_SANDBOX_PROVIDER=apple_container."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "image": {
                    "type": "string",
                    "description": "OCI image to run, for example alpine:latest or ghcr.io/company/runner:latest"
                },
                "argv": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Preferred argv command, for example [\"python\", \"script.py\"]"
                },
                "command": {
                    "type": "string",
                    "description": "Shell command fallback. Runs as /bin/sh -lc inside the container."
                },
                "env": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Environment values to pass after env_allowlist filtering."
                },
                "env_allowlist": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Names allowed from env. Never pulls from the host process environment."
                },
                "timeout_ms": {
                    "type": "integer",
                    "description": "Execution timeout in milliseconds."
                },
                "max_output_bytes": {
                    "type": "integer",
                    "description": "Maximum combined stdout/stderr bytes returned."
                },
                "network": {
                    "type": "boolean",
                    "description": "Request the default container network. Refused unless the operator set HSM_APPLE_CONTAINER_NETWORK=allow. False uses --network none --no-dns."
                },
                "read_only": {
                    "type": "boolean",
                    "description": "Run image filesystem read-only while keeping /workspace mounted."
                },
                "task_id": { "type": "string" },
                "agent_id": { "type": "string" }
            },
            "required": ["image"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let network_allowed = operator_allows_network(|name| std::env::var(name).ok());
        let req = match parse_request(params, network_allowed) {
            Ok(req) => req,
            Err(e) => return ToolOutput::error(e),
        };
        self.provider.execute(req).await
    }
}

fn parse_request(params: Value, network_allowed: bool) -> Result<SandboxExecRequest, String> {
    let image = params
        .get("image")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_IMAGE)
        .to_string();

    let argv = if let Some(items) = params.get("argv").and_then(Value::as_array) {
        let argv: Vec<String> = items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if argv.is_empty() {
            return Err("argv must contain at least one string".to_string());
        }
        argv
    } else if let Some(command) = params.get("command").and_then(Value::as_str) {
        if command.trim().is_empty() {
            return Err("command cannot be empty".to_string());
        }
        vec![
            "/bin/sh".to_string(),
            "-lc".to_string(),
            command.to_string(),
        ]
    } else {
        return Err("company_sandbox_exec requires argv or command".to_string());
    };

    let env_allowlist: BTreeSet<String> = params
        .get("env_allowlist")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();

    // `env_allowlist` only filters which caller-supplied `env` entries pass
    // through; it must never read from the host process environment.
    // `env_allowlist` is fully caller-controlled JSON input with no
    // operator-side safe list, so honoring a name against `std::env::var`
    // would let any caller request a host secret (e.g. AWS_SECRET_ACCESS_KEY)
    // by name and have it injected into, and echoed back out of, the
    // sandboxed container.
    let mut env = BTreeMap::new();
    if let Some(map) = params.get("env").and_then(Value::as_object) {
        for (key, value) in map {
            if !env_allowlist.is_empty() && !env_allowlist.contains(key) {
                continue;
            }
            if let Some(value) = value.as_str() {
                env.insert(key.clone(), value.to_string());
            }
        }
    }

    // Egress is how a sandboxed run sends data off the machine, so the caller
    // cannot grant it to itself. Refuse instead of silently downgrading so the
    // caller learns the run would not have had network.
    let network = params
        .get("network")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if network && !network_allowed {
        return Err(format!(
            "company_sandbox_exec network is disabled by operator policy ({NETWORK_POLICY_ENV} is not `allow`); rerun with network false"
        ));
    }

    Ok(SandboxExecRequest {
        image,
        argv,
        env,
        timeout_ms: params
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(1_000, MAX_TIMEOUT_MS),
        max_output_bytes: params
            .get("max_output_bytes")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
            .clamp(1024, MAX_OUTPUT_BYTES),
        network,
        read_only: params
            .get("read_only")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        task_id: params
            .get("task_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        agent_id: params
            .get("agent_id")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_env_allowlist_and_bounds() {
        let req = parse_request(
            json!({
                "image": "alpine:latest",
                "command": "echo ok",
                "env": {"SAFE": "1", "SECRET": "no"},
                "env_allowlist": ["SAFE"],
                "timeout_ms": 9_999_999,
                "max_output_bytes": 9_999_999,
                "network": false,
                "task_id": "task-1",
                "agent_id": "agent-1"
            }),
            false,
        )
        .unwrap();

        assert_eq!(req.argv, vec!["/bin/sh", "-lc", "echo ok"]);
        assert_eq!(req.env.get("SAFE").map(String::as_str), Some("1"));
        assert!(!req.env.contains_key("SECRET"));
        assert_eq!(req.timeout_ms, MAX_TIMEOUT_MS);
        assert_eq!(req.max_output_bytes, MAX_OUTPUT_BYTES);
        assert!(!req.network);
    }

    #[test]
    fn caller_cannot_grant_itself_network() {
        let error = parse_request(
            json!({"image": "alpine:latest", "argv": ["true"], "network": true}),
            false,
        )
        .expect_err("network without operator policy must be refused");

        assert!(
            error.contains(NETWORK_POLICY_ENV),
            "refusal should name the operator switch: {error}"
        );
    }

    #[test]
    fn only_the_operator_switch_grants_network() {
        let lookup = |value: Option<&'static str>| {
            move |name: &str| {
                (name == NETWORK_POLICY_ENV)
                    .then_some(value)
                    .flatten()
                    .map(str::to_string)
            }
        };
        assert!(!operator_allows_network(lookup(None)), "unset must deny");
        assert!(
            !operator_allows_network(lookup(Some("true"))),
            "only `allow` grants"
        );
        assert!(operator_allows_network(lookup(Some(" Allow "))));

        let req = parse_request(
            json!({"image": "alpine:latest", "argv": ["true"], "network": true}),
            true,
        )
        .expect("operator-granted network is accepted");
        assert!(req.network);
    }

    #[test]
    fn env_allowlist_never_reads_the_host_environment() {
        // PATH and HOME are always set in the test process; naming them must
        // not copy host values into the container.
        let req = parse_request(
            json!({"image": "alpine:latest", "argv": ["env"], "env_allowlist": ["PATH", "HOME"]}),
            false,
        )
        .unwrap();

        assert!(req.env.is_empty(), "host env leaked: {:?}", req.env.keys());
    }

    #[tokio::test]
    async fn admitted_provider_uses_owned_process_supervisor_and_bounded_metadata() {
        let provider = AppleContainerProvider {
            container_bin: "/bin/echo".to_string(),
        };
        let req = parse_request(
            json!({
                "image": "fixture:latest",
                "argv": ["probe"],
                "timeout_ms": 1_000,
                "max_output_bytes": 1_024,
                "network": false,
                "read_only": true
            }),
            false,
        )
        .unwrap();

        let output = provider.execute_admitted(req).await;

        assert!(output.success, "{:?}", output.error);
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.get("process_tree_owned")),
            Some(&json!(true))
        );
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.get("network")),
            Some(&json!(false))
        );
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.get("read_only")),
            Some(&json!(true))
        );
        assert!(output.result.contains("--network none --no-dns"));
        assert!(output.result.contains("--read-only"));
    }
}
