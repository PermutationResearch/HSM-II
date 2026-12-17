//! Wire types for the sandbox exec server and the memory projection.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MEMORY_PROJECTION_SCHEMA: &str = "hsm.company_os.sandbox_memory_projection.v1";
pub const MEMORY_PROPOSAL_SCHEMA: &str = "hsm.company_os.sandbox_memory_proposal.v1";

/// File name of the projection inside the sandbox memory directory.
pub const PROJECTION_FILE: &str = "projection.json";

/// First stdout line of the exec server once bound, followed by its address.
pub const LISTENING_BANNER: &str = "company-os-remote-execd listening ";

/// Upper bound on one proposal file; larger files are rejected, not truncated.
pub const MAX_PROPOSAL_BYTES: u64 = 64 * 1024;
/// Upper bound on the number of proposal files collected from one sandbox.
pub const MAX_PROPOSALS: usize = 256;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// One memory entry the host chose to show this run. `provenance` names the
/// host record it came from so a sandbox answer can cite it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryEntry {
    pub id: String,
    pub scope: String,
    pub content: String,
    pub provenance: String,
}

/// The read-only slice of company memory a run may see. The host builds it
/// (in the root crate, from the same selection the worker context prefix
/// uses) and the sandbox mounts it read-only. It is a snapshot, not a sync:
/// later memory writes on the host are not visible to a running sandbox.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryProjection {
    pub schema: String,
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub entries: Vec<MemoryEntry>,
}

impl MemoryProjection {
    pub fn new(company_id: Uuid, run_id: Uuid, entries: Vec<MemoryEntry>) -> Self {
        Self {
            schema: MEMORY_PROJECTION_SCHEMA.into(),
            company_id,
            run_id,
            entries,
        }
    }

    /// The exact bytes written into the sandbox.
    pub fn to_bytes(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec_pretty(self)
    }

    /// `sha256:<hex>` of [`Self::to_bytes`]. The exec server reports the digest
    /// of the file it actually sees so the host can prove the sandbox received
    /// exactly this projection.
    pub fn digest(&self) -> serde_json::Result<String> {
        Ok(format!("sha256:{}", sha256_hex(&self.to_bytes()?)))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HealthResponse {
    pub run_id: Uuid,
    pub company_id: Uuid,
    pub workspace_root: String,
    pub memory_projection_digest: String,
}

/// Run one previously uploaded, digest-pinned artifact. There is no shell and
/// no free-form command string: the program is the artifact and `args` are
/// passed as argv.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExecRequest {
    /// `sha256:<hex>` of an artifact uploaded to this sandbox.
    pub artifact: String,
    pub args: Vec<String>,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ExecResponse {
    pub exit_status: Option<i32>,
    /// Signal that terminated the command, when it did not exit normally.
    pub signal: Option<i32>,
    pub timed_out: bool,
    /// Standard base64.
    pub stdout_b64: String,
    pub stderr_b64: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub wall_ms: u64,
    /// User + system CPU of the command's process tree, as reported by the
    /// sandbox kernel.
    pub cpu_ms: u64,
}

/// What a sandbox command wants written to company memory. It is a request,
/// not a write: the host routes it through memory admission (which may
/// accept, reject, or quarantine it).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryProposal {
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub cites: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CollectedProposal {
    pub file: String,
    pub digest: String,
    pub proposal: MemoryProposal,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RejectedProposal {
    pub file: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProposalsResponse {
    pub schema: String,
    pub proposals: Vec<CollectedProposal>,
    pub rejected: Vec<RejectedProposal>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ShutdownResponse {
    pub exec_count: u64,
    pub exec_wall_ms: u64,
    pub exec_cpu_ms: u64,
}
