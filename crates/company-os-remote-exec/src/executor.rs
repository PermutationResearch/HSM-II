//! [`CommandExecutor`] for the typed command lane that runs in a sandbox.
//!
//! The runner's contract is unchanged: it still admits, retries, and records
//! the receipt. Only where the prepared program runs moves. `prepare` builds
//! on the host exactly as [`ProcessExecutor`] does, then uploads the binary
//! by digest; `execute` runs that digest inside the sandbox.
//!
//! The host build must target the sandbox's platform. With
//! [`crate::LocalProcessProvider`] that is the host itself; a Linux microVM
//! provider needs a Linux build of the typed target (see the design note).

use crate::client::SandboxClient;
use crate::protocol::{ExecRequest, ProposalsResponse, ShutdownResponse};
use crate::provider::Sandbox;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use company_os_command_runner::{
    CommandCost, CommandExecutor, CommandOutput, CommandTarget, PreparedCommand, ProcessExecutor,
};
use company_os_core::command_registry::StdioMode;
use company_os_run_capability::SignedGrant;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Unit recorded on per-command receipts: `amount_microunits` is micro-USD.
pub const COST_UNIT: &str = "usd";

pub struct RemoteExecutor {
    local: ProcessExecutor,
    sandbox: Option<Box<dyn Sandbox>>,
    client: SandboxClient,
    memory_projection_digest: String,
    /// Host program path -> uploaded artifact digest.
    artifacts: Mutex<HashMap<PathBuf, String>>,
}

/// What a finished sandbox run hands back to the host.
#[derive(Debug)]
pub struct RemoteRunReport {
    pub sandbox_id: String,
    pub memory_projection_digest: String,
    /// Memory write requests. The host must submit each through memory
    /// admission; none of them has been written anywhere yet.
    pub proposals: ProposalsResponse,
    pub exec: ShutdownResponse,
    /// Wall time from provision to destroy: what a per-second provider bills.
    pub lifetime: Duration,
    pub rate_card: &'static str,
    pub estimated_cost_micro_usd: u64,
}

impl RemoteExecutor {
    /// Bind to a provisioned sandbox and prove it booted with exactly the
    /// memory projection the host built (`expected_memory_digest`).
    pub fn connect(
        local: ProcessExecutor,
        sandbox: Box<dyn Sandbox>,
        grant: &SignedGrant,
        expected_memory_digest: &str,
    ) -> Result<Self> {
        let client = SandboxClient::new(sandbox.endpoint(), grant);
        let health = client.health().context("sandbox health check")?;
        if health.memory_projection_digest != expected_memory_digest {
            bail!(
                "sandbox memory projection {} does not match the host projection {}",
                health.memory_projection_digest,
                expected_memory_digest
            );
        }
        Ok(Self {
            local,
            sandbox: Some(sandbox),
            client,
            memory_projection_digest: health.memory_projection_digest,
            artifacts: Mutex::new(HashMap::new()),
        })
    }

    fn sandbox(&self) -> Result<&dyn Sandbox> {
        self.sandbox
            .as_deref()
            .ok_or_else(|| anyhow!("sandbox was already destroyed"))
    }

    /// Collect memory proposals, stop the exec server, and destroy the
    /// sandbox. If this fails part-way, dropping `self` still destroys it.
    pub fn finish(mut self) -> Result<RemoteRunReport> {
        let proposals = self.client.proposals().context("collect proposals")?;
        let exec = self.client.shutdown().context("shut down exec server")?;
        let sandbox = self
            .sandbox
            .take()
            .ok_or_else(|| anyhow!("sandbox was already destroyed"))?;
        let sandbox_id = sandbox.id().to_owned();
        let shape = sandbox.shape();
        let rate_card = sandbox.rate_card().clone();
        let lifetime = sandbox.destroy().context("destroy sandbox")?;
        Ok(RemoteRunReport {
            sandbox_id,
            memory_projection_digest: self.memory_projection_digest.clone(),
            proposals,
            exec,
            lifetime,
            rate_card: rate_card.name,
            estimated_cost_micro_usd: rate_card.estimate_micro_usd(shape, lifetime),
        })
    }
}

impl CommandExecutor for &RemoteExecutor {
    fn prepare(&self, target: &CommandTarget, timeout: Duration) -> Result<PreparedCommand> {
        let prepared = self.local.prepare(target, timeout)?;
        let bytes = fs::read(&prepared.program)
            .with_context(|| format!("read built artifact {}", prepared.program.display()))?;
        let digest = self
            .client
            .upload_artifact(&bytes)
            .context("upload artifact to sandbox")?;
        self.artifacts
            .lock()
            .map_err(|_| anyhow!("artifact map poisoned"))?
            .insert(prepared.program.clone(), digest);
        Ok(prepared)
    }

    fn execute(&self, prepared: &PreparedCommand, timeout: Duration) -> Result<CommandOutput> {
        if prepared.stdio == StdioMode::Streaming {
            bail!("the remote executor does not stream stdio; run streaming operations locally");
        }
        let artifact = self
            .artifacts
            .lock()
            .map_err(|_| anyhow!("artifact map poisoned"))?
            .get(&prepared.program)
            .cloned()
            .ok_or_else(|| anyhow!("program was not prepared for this sandbox"))?;
        let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        let response = self.client.exec(&ExecRequest {
            artifact,
            args: prepared.argv.clone(),
            timeout_ms,
        })?;
        let stdout = STANDARD.decode(&response.stdout_b64)?;
        let mut stderr = STANDARD.decode(&response.stderr_b64)?;
        for (stream, truncated) in [
            ("stdout", response.stdout_truncated),
            ("stderr", response.stderr_truncated),
        ] {
            if truncated {
                stderr.extend_from_slice(
                    format!("\n[company-os-remote-exec] sandbox {stream} was truncated\n")
                        .as_bytes(),
                );
            }
        }
        if let (Some(signal), false) = (response.signal, response.timed_out) {
            stderr.extend_from_slice(
                format!("\n[company-os-remote-exec] sandbox command killed by signal {signal}\n")
                    .as_bytes(),
            );
        }
        let sandbox = self.sandbox()?;
        let cost = sandbox
            .rate_card()
            .estimate_micro_usd(sandbox.shape(), Duration::from_millis(response.wall_ms));
        Ok(CommandOutput {
            stdout,
            stderr,
            stdout_digest: None,
            streamed: false,
            exit_status: response.exit_status,
            timed_out: response.timed_out,
            stdout_truncated: response.stdout_truncated,
            stderr_truncated: response.stderr_truncated,
            // The command ran inside the sandbox; nothing it did reached the
            // host. Proposed memory writes are reported by `finish`.
            observed_side_effects: Vec::new(),
            cost: Some(CommandCost {
                amount_microunits: cost,
                unit: COST_UNIT.into(),
            }),
        })
    }
}
