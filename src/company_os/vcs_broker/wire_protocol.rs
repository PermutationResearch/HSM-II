use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use uuid::Uuid;

// The narrow import set makes "no store, tenancy, or filesystem" checkable at
// a glance instead of by grep, and a glob would quietly re-admit all of it the
// first time a broker helper is added here.
use super::{
    VcsBackendKind, VcsRewindPhaseBoundary, VcsWorkspaceMutationCapability,
    VCS_BROKER_MAX_FRAME_BYTES, VCS_BROKER_PROTOCOL_VERSION,
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum VcsBrokerResponseStatus {
    Success,
    Error,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerResponse {
    protocol_version: u16,
    request_id: Uuid,
    status: VcsBrokerResponseStatus,
    workspace_slug: Option<String>,
    content_digest: Option<String>,
    vcs_commit_id: Option<String>,
    vcs_change_id: Option<String>,
    review_artifact_id: Option<Uuid>,
    error_class: Option<String>,
}

impl VcsBrokerResponse {
    pub fn from_json(value: serde_json::Value) -> Result<Self, String> {
        let response: Self = serde_json::from_value(value)
            .map_err(|error| format!("VCS broker response schema is invalid: {error}"))?;
        response.validate()?;
        Ok(response)
    }

    pub(super) fn success(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
    ) -> Result<Self, String> {
        let response = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            status: VcsBrokerResponseStatus::Success,
            workspace_slug: Some(workspace_slug.to_string()),
            content_digest: Some(content_digest.to_string()),
            vcs_commit_id: Some(vcs_commit_id.to_string()),
            vcs_change_id: vcs_change_id.map(str::to_string),
            review_artifact_id: None,
            error_class: None,
        };
        response.validate()?;
        Ok(response)
    }

    pub(super) fn error(request_id: Uuid, error_class: &str) -> Result<Self, String> {
        let response = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            status: VcsBrokerResponseStatus::Error,
            workspace_slug: None,
            content_digest: None,
            vcs_commit_id: None,
            vcs_change_id: None,
            review_artifact_id: None,
            error_class: Some(error_class.to_string()),
        };
        response.validate()?;
        Ok(response)
    }

    pub(super) fn review_success(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
        review_artifact_id: Uuid,
    ) -> Result<Self, String> {
        let mut response = Self::success(
            request_id,
            workspace_slug,
            content_digest,
            vcs_commit_id,
            vcs_change_id,
        )?;
        response.review_artifact_id = Some(review_artifact_id);
        response.validate()?;
        Ok(response)
    }

    #[cfg(test)]
    pub(super) fn success_for_test(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
    ) -> Self {
        Self::success(
            request_id,
            workspace_slug,
            content_digest,
            vcs_commit_id,
            vcs_change_id,
        )
        .unwrap()
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.protocol_version != VCS_BROKER_PROTOCOL_VERSION || self.request_id.is_nil() {
            return Err("VCS broker response identity is invalid".to_string());
        }
        match self.status {
            VcsBrokerResponseStatus::Success => {
                let workspace_slug = self.workspace_slug.as_deref().unwrap_or_default();
                let digest = self.content_digest.as_deref().unwrap_or_default();
                let commit = self.vcs_commit_id.as_deref().unwrap_or_default();
                if workspace_slug.is_empty()
                    || workspace_slug.len() > 256
                    || !workspace_slug.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
                    || digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    || !matches!(commit.len(), 40 | 64)
                    || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                    || self
                        .vcs_change_id
                        .as_ref()
                        .is_some_and(|change| change.is_empty() || change.len() > 128)
                    || self.review_artifact_id.is_some_and(|id| id.is_nil())
                    || self.error_class.is_some()
                {
                    return Err("VCS broker success response is invalid".to_string());
                }
            }
            VcsBrokerResponseStatus::Error => {
                let error_class = self.error_class.as_deref().unwrap_or_default();
                if self.workspace_slug.is_some()
                    || self.content_digest.is_some()
                    || self.vcs_commit_id.is_some()
                    || self.vcs_change_id.is_some()
                    || self.review_artifact_id.is_some()
                    || error_class.is_empty()
                    || error_class.len() > 64
                    || !error_class.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
                {
                    return Err("VCS broker error response is invalid".to_string());
                }
            }
        }
        Ok(())
    }

    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn is_success(&self) -> bool {
        self.status == VcsBrokerResponseStatus::Success
    }

    pub fn workspace_slug(&self) -> Option<&str> {
        self.workspace_slug.as_deref()
    }

    pub fn content_digest(&self) -> Option<&str> {
        self.content_digest.as_deref()
    }

    pub fn vcs_commit_id(&self) -> Option<&str> {
        self.vcs_commit_id.as_deref()
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }

    pub fn review_artifact_id(&self) -> Option<Uuid> {
        self.review_artifact_id
    }

    pub fn error_class(&self) -> Option<&str> {
        self.error_class.as_deref()
    }
}

// Request/response schemas and bounded framing live together here.
// Database-backed authorization stays in the parent, keeping this module free
// of stores, tenancy authority, and filesystem paths.

/// Blocking read of the single request frame from a one-shot control
/// connection. Split from the authorization step so the daemon path can run
/// it on the blocking pool while the sqlx authorization stays async.
pub(super) fn receive_broker_request_frame(
    stream: &mut UnixStream,
) -> Result<VcsBrokerRequest, String> {
    let outcome = (|| {
        let mut restore_blocking = false;
        if let Err(error) = stream.set_read_timeout(Some(std::time::Duration::from_secs(5))) {
            // macOS returns EINVAL from setsockopt(SO_RCVTIMEO) once the peer's
            // write end is fully closed. The verified peer identity was already
            // captured. Rather than read with no deadline (which would hang a
            // worker if that invariant were ever violated and a writer persisted),
            // switch to non-blocking: for an AF_UNIX stream a genuinely closed
            // peer's frame is already buffered and drains to a clean EOF, while any
            // lingering writer yields WouldBlock and fails closed instead of
            // hanging. Every other install failure stays fail-closed.
            if error.raw_os_error() != Some(libc::EINVAL) {
                return Err(format!(
                    "VCS broker read deadline cannot be installed: {error}"
                ));
            }
            stream.set_nonblocking(true).map_err(|error| {
                format!("VCS broker read fail-closed mode cannot be installed: {error}")
            })?;
            restore_blocking = true;
        }
        let mut frame = Vec::new();
        {
            let mut limited =
                BufReader::new(&mut *stream).take((VCS_BROKER_MAX_FRAME_BYTES + 1) as u64);
            limited
                .read_until(b'\n', &mut frame)
                .map_err(|error| format!("VCS broker frame read failed: {error}"))?;
            if frame.len() > VCS_BROKER_MAX_FRAME_BYTES {
                return Err(format!(
                    "VCS broker frame exceeds {VCS_BROKER_MAX_FRAME_BYTES} bytes"
                ));
            }
            if frame.last() != Some(&b'\n') {
                return Err("VCS broker frame is incomplete".to_string());
            }
            let mut trailing = [0_u8; 1];
            let trailing_bytes = limited
                .read(&mut trailing)
                .map_err(|error| format!("VCS broker one-shot control seal failed: {error}"))?;
            if trailing_bytes != 0 {
                return Err(
                    "VCS broker control connection contains more than one request".to_string(),
                );
            }
        }
        if restore_blocking {
            // Restore blocking mode so the caller's acknowledgement write behaves
            // normally under its own write deadline.
            stream
                .set_nonblocking(false)
                .map_err(|error| format!("VCS broker blocking mode cannot be restored: {error}"))?;
        }
        frame.pop();
        let value = serde_json::from_slice(&frame)
            .map_err(|error| format!("VCS broker frame is invalid JSON: {error}"))?;
        VcsBrokerRequest::from_json(value)
    })();
    crate::control_loop_metrics::record(|metrics| {
        metrics.observe_broker_frame(if outcome.is_ok() {
            crate::control_loop_metrics::BrokerFrameOutcome::Accepted
        } else {
            crate::control_loop_metrics::BrokerFrameOutcome::Rejected
        });
    });
    outcome
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerRequest {
    // Same reasoning as `VcsBrokerAuthorization` below: readable throughout the
    // broker, opaque outside it. `protocol_version` in particular is a claim,
    // not a fact — it is checked in `from_json` before anything else reads the
    // rest of the frame.
    pub(super) protocol_version: u16,
    pub(super) request_id: Uuid,
    pub(super) authorization: VcsBrokerAuthorization,
    pub(super) operation: VcsBrokerOperation,
}

impl VcsBrokerRequest {
    #[allow(clippy::too_many_arguments)]
    pub fn new_authorized(
        request_id: Uuid,
        capability_hash: VcsWorkspaceMutationCapability,
        company_id: Uuid,
        repository_id: Uuid,
        repository_generation: u64,
        task_id: Uuid,
        run_id: Uuid,
        agent_id: String,
        workspace_generation: u64,
        backend: VcsBackendKind,
        operation: VcsBrokerOperation,
    ) -> Result<Self, String> {
        let request = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            authorization: VcsBrokerAuthorization {
                capability_hash,
                company_id,
                repository_id,
                repository_generation,
                task_id,
                run_id,
                agent_id,
                workspace_generation,
                backend,
            },
            operation,
        };
        if request.request_id.is_nil()
            || request.authorization.company_id.is_nil()
            || request.authorization.repository_id.is_nil()
            || request.authorization.task_id.is_nil()
            || request.authorization.run_id.is_nil()
            || request.authorization.repository_generation == 0
            || request.authorization.workspace_generation == 0
        {
            return Err("VCS broker request identities and generations are invalid".to_string());
        }
        let agent_id = request.authorization.agent_id.as_str();
        if agent_id.is_empty()
            || agent_id.len() > 128
            || agent_id == "."
            || agent_id == ".."
            || !agent_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err("VCS broker agent ID is invalid".to_string());
        }
        Ok(request)
    }

    pub fn from_json(value: serde_json::Value) -> Result<Self, String> {
        let request: Self = serde_json::from_value(value)
            .map_err(|error| format!("invalid VCS broker request: {error}"))?;
        if request.protocol_version != VCS_BROKER_PROTOCOL_VERSION {
            return Err("unsupported VCS broker protocol version".to_string());
        }
        if request.request_id.is_nil()
            || request.authorization.company_id.is_nil()
            || request.authorization.repository_id.is_nil()
            || request.authorization.task_id.is_nil()
            || request.authorization.run_id.is_nil()
        {
            return Err("VCS broker identities must not be nil".to_string());
        }
        if request.authorization.repository_generation == 0
            || request.authorization.workspace_generation == 0
        {
            return Err("VCS broker generations must be positive".to_string());
        }
        Ok(request)
    }

    pub fn protocol_version(&self) -> u16 {
        self.protocol_version
    }

    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn authorization(&self) -> &VcsBrokerAuthorization {
        &self.authorization
    }

    pub fn operation(&self) -> &VcsBrokerOperation {
        &self.operation
    }
}

impl std::fmt::Debug for VcsBrokerRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerRequest")
            .field("protocol_version", &self.protocol_version)
            .field("request_id", &self.request_id)
            .field("authorization", &self.authorization)
            .field("operation", &self.operation)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerAuthorization {
    // `pub(super)` and no wider. This is the claim a client makes about itself,
    // and `authorization::authorize_broker_request` has to read every field to
    // check it against the database. Outside the broker it stays opaque —
    // nothing beyond this subtree should be able to read an unverified claim,
    // let alone mistake one for a verified identity.
    #[serde(deserialize_with = "deserialize_mutation_capability")]
    pub(super) capability_hash: VcsWorkspaceMutationCapability,
    pub(super) company_id: Uuid,
    pub(super) repository_id: Uuid,
    pub(super) repository_generation: u64,
    pub(super) task_id: Uuid,
    pub(super) run_id: Uuid,
    #[serde(deserialize_with = "deserialize_agent_id")]
    pub(super) agent_id: String,
    pub(super) workspace_generation: u64,
    pub(super) backend: VcsBackendKind,
}

impl VcsBrokerAuthorization {
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
}

impl std::fmt::Debug for VcsBrokerAuthorization {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerAuthorization")
            .field("capability_hash", &self.capability_hash)
            .field("company_id", &self.company_id)
            .field("repository_id", &self.repository_id)
            .field("repository_generation", &self.repository_generation)
            .field("task_id", &self.task_id)
            .field("run_id", &self.run_id)
            .field("agent_id", &self.agent_id)
            .field("workspace_generation", &self.workspace_generation)
            .field("backend", &self.backend)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsBrokerOperation {
    ProvisionWorkspace,
    /// Freeze the edited published worktree, derive an authoritative bounded
    /// diff from broker-private repository metadata, publish the frozen bytes,
    /// and persist the review artifact before completing the publication.
    PublishWorkspaceReview,
    CheckpointRewind {
        snapshot_id: Uuid,
        phase_boundary: VcsRewindPhaseBoundary,
    },
    RestoreRewind {
        snapshot_id: Uuid,
    },
}

impl<'de> Deserialize<'de> for VcsBrokerOperation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OperationWire {
            kind: OperationKind,
            #[serde(default)]
            snapshot_id: Option<Uuid>,
            #[serde(default)]
            phase_boundary: Option<VcsRewindPhaseBoundary>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum OperationKind {
            ProvisionWorkspace,
            PublishWorkspaceReview,
            CheckpointRewind,
            RestoreRewind,
        }

        let wire = OperationWire::deserialize(deserializer)?;
        match wire.kind {
            OperationKind::ProvisionWorkspace
                if wire.snapshot_id.is_none() && wire.phase_boundary.is_none() =>
            {
                Ok(Self::ProvisionWorkspace)
            }
            OperationKind::PublishWorkspaceReview
                if wire.snapshot_id.is_none() && wire.phase_boundary.is_none() =>
            {
                Ok(Self::PublishWorkspaceReview)
            }
            OperationKind::CheckpointRewind => match (wire.snapshot_id, wire.phase_boundary) {
                (Some(snapshot_id), Some(phase_boundary)) if !snapshot_id.is_nil() => {
                    Ok(Self::CheckpointRewind {
                        snapshot_id,
                        phase_boundary,
                    })
                }
                _ => Err(serde::de::Error::custom(
                    "checkpoint_rewind requires a non-nil snapshot_id and phase_boundary",
                )),
            },
            OperationKind::RestoreRewind => match (wire.snapshot_id, wire.phase_boundary) {
                (Some(snapshot_id), None) if !snapshot_id.is_nil() => {
                    Ok(Self::RestoreRewind { snapshot_id })
                }
                _ => Err(serde::de::Error::custom(
                    "restore_rewind requires only a non-nil snapshot_id",
                )),
            },
            OperationKind::ProvisionWorkspace | OperationKind::PublishWorkspaceReview => {
                Err(serde::de::Error::custom(
                    "workspace publication operations do not accept rewind fields",
                ))
            }
        }
    }
}

fn deserialize_mutation_capability<'de, D>(
    deserializer: D,
) -> Result<VcsWorkspaceMutationCapability, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    VcsWorkspaceMutationCapability::from_bearer_hash_owned(value)
        .map_err(serde::de::Error::custom)
}

fn deserialize_agent_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;
    if value.is_empty()
        || value.len() > 128
        || value == "."
        || value == ".."
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(serde::de::Error::custom(
            "VCS broker agent ID is not a safe identifier",
        ));
    }
    Ok(value)
}
