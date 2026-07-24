use crate::company_os::vcs_backend::VcsBackendKind;
use crate::company_os::vcs_workspace_ledger::{
    VcsRewindPhaseBoundary, VcsWorkspaceMutationCapability,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const VCS_BROKER_PROTOCOL_VERSION: u16 = 2;
const VCS_BROKER_MAX_FRAME_BYTES: usize = 16 * 1024;
const VCS_BROKER_MAX_CONTENT_ENTRIES: usize = 100_000;
const VCS_BROKER_MAX_CONTENT_BYTES: u64 = 1024 * 1024 * 1024;
const VCS_BROKER_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const VCS_BROKER_COMMAND_OUTPUT_LIMIT: usize = 1024 * 1024;
const VCS_BROKER_VAULT_CHILDREN: [&str; 5] = [
    "repositories",
    "staging",
    "published",
    "rewinds",
    "executables",
];
const VCS_BROKER_MAX_STAGING_ENTRIES: usize = 128;
const VCS_BROKER_MAX_CONCURRENT_CONNECTIONS: usize = 32;
pub const VCS_BROKER_DATABASE_LOGIN: &str = "hsm_vcs_broker_login";

pub struct VcsBrokerServer {
    listener: tokio::net::UnixListener,
    peer_policy: VcsBrokerPeerPolicy,
}

pub async fn attest_broker_database_login(pool: &sqlx::PgPool) -> Result<(), String> {
    let identity = sqlx::query_as::<
        _,
        (
            String,
            String,
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
            i32,
        ),
    >(
        r#"SELECT session_user, current_user,
                  r.rolcanlogin, r.rolinherit, r.rolsuper, r.rolcreatedb,
                  r.rolcreaterole, r.rolbypassrls, r.rolreplication, r.rolconnlimit
             FROM pg_roles r
            WHERE r.rolname = session_user"#,
    )
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("VCS broker database identity attestation failed: {error}"))?
    .ok_or_else(|| "VCS broker database login is not catalogued".to_string())?;
    if identity.0 != VCS_BROKER_DATABASE_LOGIN
        || identity.1 != VCS_BROKER_DATABASE_LOGIN
        || !identity.2
        || identity.3
        || identity.4
        || identity.5
        || identity.6
        || identity.7
        // rolreplication must be false: a replication-capable login could stream
        // logical-decoding output for data exfiltration undetected otherwise.
        || identity.8
        || identity.9 != 4
    {
        return Err("VCS broker database login authority is invalid".to_string());
    }
    let memberships = sqlx::query_as::<_, (bool, bool, bool, bool)>(
        r#"SELECT pg_has_role(session_user, 'hsm_vcs_broker', 'SET'),
                  pg_has_role(session_user, 'hsm_admin', 'SET'),
                  pg_has_role(session_user, 'hsm_vcs_ledger_owner', 'SET'),
                  pg_has_role(session_user, 'hsm_vcs_ledger_client', 'SET')"#,
    )
    .fetch_one(pool)
    .await
    .map_err(|error| format!("VCS broker database membership attestation failed: {error}"))?;
    if !memberships.0 || memberships.1 || memberships.2 || memberships.3 {
        return Err("VCS broker database role membership is over-privileged".to_string());
    }
    Ok(())
}

impl VcsBrokerServer {
    pub fn bind(
        socket: &Path,
        broker_uid: u32,
        broker_gid: u32,
        peer_policy: VcsBrokerPeerPolicy,
    ) -> Result<Self, String> {
        if !socket.is_absolute() {
            return Err("VCS broker socket path must be absolute".to_string());
        }
        let parent = socket
            .parent()
            .ok_or_else(|| "VCS broker socket parent is unavailable".to_string())?;
        let parent_metadata = std::fs::symlink_metadata(parent).map_err(|error| {
            format!("VCS broker socket parent metadata is unavailable: {error}")
        })?;
        if !parent_metadata.is_dir() || parent_metadata.file_type().is_symlink() {
            return Err("VCS broker socket parent must be a non-symlink directory".to_string());
        }
        if parent_metadata.uid() != broker_uid || parent_metadata.gid() != broker_gid {
            return Err("VCS broker socket parent ownership is invalid".to_string());
        }
        if parent_metadata.mode() & 0o7777 != 0o710 {
            return Err("VCS broker socket parent must have mode 0710".to_string());
        }
        match std::fs::symlink_metadata(socket) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(
                    "VCS broker socket already exists; automatic replacement is forbidden"
                        .to_string(),
                );
            }
            Err(error) => {
                return Err(format!("VCS broker socket preflight failed: {error}"));
            }
        }

        let listener = tokio::net::UnixListener::bind(socket)
            .map_err(|error| format!("VCS broker socket bind failed closed: {error}"))?;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660))
            .map_err(|error| format!("VCS broker socket permissions cannot be applied: {error}"))?;
        let metadata = std::fs::symlink_metadata(socket)
            .map_err(|error| format!("VCS broker socket cannot be revalidated: {error}"))?;
        if !metadata.file_type().is_socket()
            || metadata.file_type().is_symlink()
            || metadata.uid() != broker_uid
            || metadata.gid() != broker_gid
            || metadata.mode() & 0o7777 != 0o660
        {
            return Err(
                "VCS broker socket identity or permissions drifted during bind".to_string(),
            );
        }
        Ok(Self {
            listener,
            peer_policy,
        })
    }

    pub async fn accept_authorized(
        &self,
        pool: &sqlx::PgPool,
    ) -> Result<AuthorizedVcsBrokerEnvelope, String> {
        self.accept_authorized_connection(pool)
            .await
            .map(|(_, envelope)| envelope)
    }

    async fn accept_authorized_connection(
        &self,
        pool: &sqlx::PgPool,
    ) -> Result<(UnixStream, AuthorizedVcsBrokerEnvelope), String> {
        let mut control_stream = self.accept_connection().await?;
        let peer = verify_broker_peer(&control_stream, &self.peer_policy)?;
        let response_stream = receive_one_shot_broker_stream(&control_stream)?;
        let envelope =
            receive_authorized_broker_request_for_peer(pool, &mut control_stream, peer).await?;
        write_broker_control_ack(&mut control_stream)?;
        Ok((response_stream, envelope))
    }

    async fn accept_connection(&self) -> Result<UnixStream, String> {
        let (stream, _) = self
            .listener
            .accept()
            .await
            .map_err(|error| format!("VCS broker accept failed: {error}"))?;
        let stream = stream
            .into_std()
            .map_err(|error| format!("VCS broker accepted socket conversion failed: {error}"))?;
        stream.set_nonblocking(false).map_err(|error| {
            format!("VCS broker accepted socket cannot become bounded: {error}")
        })?;
        Ok(stream)
    }

    pub async fn serve_one(
        &self,
        pool: &sqlx::PgPool,
        provisioner: &VcsBrokerProvisioner,
    ) -> Result<(), String> {
        let stream = self.accept_connection().await?;
        self.serve_connection(pool, provisioner, stream).await
    }

    // Blocking I/O note: verify_broker_peer, receive_one_shot_broker_stream,
    // receive_authorized_broker_request_for_peer (read path), and the ack/response
    // writes are synchronous socket operations. They run directly on tokio worker
    // threads rather than under spawn_blocking. This is bounded by:
    //   1. VCS_BROKER_MAX_CONCURRENT_CONNECTIONS (32 admission slots)
    //   2. Per-call timeouts: peer verification (fast getpeereid), recvmsg (30s),
    //      frame read (5s), ack/response writes (5s each)
    //   3. The async Postgres authorization query in receive_authorized_broker_request_for_peer
    //      runs on a separate tokio task via sqlx
    // Future defense-in-depth: isolate the recvmsg+read_until path under
    // spawn_blocking using fd reconstruction if the 32-slot cap is raised.
    async fn serve_connection(
        &self,
        pool: &sqlx::PgPool,
        provisioner: &VcsBrokerProvisioner,
        mut control_stream: UnixStream,
    ) -> Result<(), String> {
        let peer = verify_broker_peer(&control_stream, &self.peer_policy)?;
        let mut response_stream = receive_one_shot_broker_stream(&control_stream)?;
        let envelope =
            receive_authorized_broker_request_for_peer(pool, &mut control_stream, peer).await?;
        write_broker_control_ack(&mut control_stream)?;
        let request_id = envelope.request.request_id;
        match provisioner.provision(pool, envelope).await {
            Ok(response) => write_broker_response(&mut response_stream, &response),
            Err(error) => {
                let error_class = if error.contains("active shared-workspace lease") {
                    "active_leases"
                } else if error.contains("generation drifted") {
                    "generation_drift"
                } else if error.contains("rewind point is unavailable") {
                    "not_found"
                } else if error.contains("Jujutsu executable is not configured") {
                    "backend_unavailable"
                } else {
                    "provision_failed"
                };
                let response = VcsBrokerResponse::error(request_id, error_class)?;
                write_broker_response(&mut response_stream, &response).map_err(|write_error| {
                    format!("{error}; VCS broker sanitized error response failed: {write_error}")
                })?;
                Err(error)
            }
        }
    }
}

impl std::fmt::Debug for VcsBrokerServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerServer")
            .field("peer_policy", &self.peer_policy)
            .finish_non_exhaustive()
    }
}

pub struct VcsBrokerClient {
    control_stream: UnixStream,
    response_stream: Option<UnixStream>,
    request_handed_off: bool,
    verified_server: VerifiedVcsBrokerPeer,
}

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
    error_class: Option<String>,
}

impl VcsBrokerResponse {
    pub fn from_json(value: serde_json::Value) -> Result<Self, String> {
        let response: Self = serde_json::from_value(value)
            .map_err(|error| format!("VCS broker response schema is invalid: {error}"))?;
        response.validate()?;
        Ok(response)
    }

    fn success(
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
            error_class: None,
        };
        response.validate()?;
        Ok(response)
    }

    fn error(request_id: Uuid, error_class: &str) -> Result<Self, String> {
        let response = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            status: VcsBrokerResponseStatus::Error,
            workspace_slug: None,
            content_digest: None,
            vcs_commit_id: None,
            vcs_change_id: None,
            error_class: Some(error_class.to_string()),
        };
        response.validate()?;
        Ok(response)
    }

    #[cfg(test)]
    fn success_for_test(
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

    fn validate(&self) -> Result<(), String> {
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

    pub fn error_class(&self) -> Option<&str> {
        self.error_class.as_deref()
    }
}

impl VcsBrokerClient {
    pub fn connect(socket: &Path, broker_uid: u32, broker_gid: u32) -> Result<Self, String> {
        if !socket.is_absolute() {
            return Err("VCS broker socket path must be absolute".to_string());
        }
        let parent = socket
            .parent()
            .ok_or_else(|| "VCS broker socket parent is unavailable".to_string())?;
        let parent_metadata = std::fs::symlink_metadata(parent).map_err(|error| {
            format!("VCS broker socket parent metadata is unavailable: {error}")
        })?;
        if !parent_metadata.is_dir() || parent_metadata.file_type().is_symlink() {
            return Err("VCS broker socket parent must be a non-symlink directory".to_string());
        }
        if parent_metadata.uid() != broker_uid || parent_metadata.gid() != broker_gid {
            return Err("VCS broker socket parent ownership is invalid".to_string());
        }
        if parent_metadata.mode() & 0o7777 != 0o710 {
            return Err("VCS broker socket parent must have mode 0710".to_string());
        }

        let metadata = match std::fs::symlink_metadata(socket) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(
                    "VCS broker socket is unavailable; direct VCS fallback is forbidden"
                        .to_string(),
                );
            }
            Err(error) => {
                return Err(format!(
                    "VCS broker socket metadata is unavailable: {error}"
                ));
            }
        };
        if !metadata.file_type().is_socket() || metadata.file_type().is_symlink() {
            return Err("VCS broker endpoint must be a non-symlink Unix socket".to_string());
        }
        if metadata.uid() != broker_uid || metadata.gid() != broker_gid {
            return Err("VCS broker socket ownership is invalid".to_string());
        }
        if metadata.mode() & 0o7777 != 0o660 {
            return Err("VCS broker socket must have mode 0660".to_string());
        }

        let stream = UnixStream::connect(socket)
            .map_err(|error| format!("VCS broker connection failed closed: {error}"))?;
        let policy = VcsBrokerPeerPolicy::new(broker_uid, broker_gid)?;
        let verified_server = verify_broker_peer(&stream, &policy)?;
        Ok(Self {
            control_stream: stream,
            response_stream: None,
            request_handed_off: false,
            verified_server,
        })
    }

    pub fn verified_server(&self) -> VerifiedVcsBrokerPeer {
        self.verified_server
    }

    pub fn stream(&self) -> &UnixStream {
        &self.control_stream
    }

    pub fn send_request(&mut self, request: &VcsBrokerRequest) -> Result<(), String> {
        let (broker_response_stream, agent_response_stream) = UnixStream::pair()
            .map_err(|error| format!("VCS broker response channel creation failed: {error}"))?;
        self.handoff_request(request, &broker_response_stream)?;
        drop(broker_response_stream);
        self.response_stream = Some(agent_response_stream);
        Ok(())
    }

    pub fn handoff_request(
        &mut self,
        request: &VcsBrokerRequest,
        response_stream: &UnixStream,
    ) -> Result<(), String> {
        #[derive(Serialize)]
        struct WireRequest<'a> {
            protocol_version: u16,
            request_id: Uuid,
            authorization: WireAuthorization<'a>,
            operation: WireOperation<'a>,
        }

        #[derive(Serialize)]
        struct WireAuthorization<'a> {
            capability_hash: &'a str,
            company_id: Uuid,
            repository_id: Uuid,
            repository_generation: u64,
            task_id: Uuid,
            run_id: Uuid,
            agent_id: &'a str,
            workspace_generation: u64,
            backend: VcsBackendKind,
        }

        #[derive(Serialize)]
        struct WireOperation<'a> {
            kind: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            snapshot_id: Option<Uuid>,
            #[serde(skip_serializing_if = "Option::is_none")]
            phase_boundary: Option<VcsRewindPhaseBoundary>,
        }

        let authorization = request.authorization();
        let operation = match request.operation() {
            VcsBrokerOperation::ProvisionWorkspace => WireOperation {
                kind: "provision_workspace",
                snapshot_id: None,
                phase_boundary: None,
            },
            VcsBrokerOperation::CheckpointRewind {
                snapshot_id,
                phase_boundary,
            } => WireOperation {
                kind: "checkpoint_rewind",
                snapshot_id: Some(*snapshot_id),
                phase_boundary: Some(*phase_boundary),
            },
            VcsBrokerOperation::RestoreRewind { snapshot_id } => WireOperation {
                kind: "restore_rewind",
                snapshot_id: Some(*snapshot_id),
                phase_boundary: None,
            },
        };
        let wire = WireRequest {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            authorization: WireAuthorization {
                capability_hash: authorization.capability_hash.as_str(),
                company_id: authorization.company_id,
                repository_id: authorization.repository_id,
                repository_generation: authorization.repository_generation,
                task_id: authorization.task_id,
                run_id: authorization.run_id,
                agent_id: &authorization.agent_id,
                workspace_generation: authorization.workspace_generation,
                backend: authorization.backend,
            },
            operation,
        };
        if self.request_handed_off {
            return Err("VCS broker control connection is one-shot".to_string());
        }
        send_one_shot_broker_stream(&self.control_stream, response_stream)?;
        self.control_stream
            .set_write_timeout(Some(std::time::Duration::from_secs(5)))
            .map_err(|error| format!("VCS broker write deadline cannot be installed: {error}"))?;
        let mut writer =
            BoundedBrokerWriter::new(&mut self.control_stream, VCS_BROKER_MAX_FRAME_BYTES);
        serde_json::to_writer(&mut writer, &wire)
            .map_err(|error| format!("VCS broker request serialization failed: {error}"))?;
        writer
            .write_all(b"\n")
            .and_then(|_| writer.flush())
            .map_err(|error| format!("VCS broker request send failed closed: {error}"))?;
        self.control_stream
            .shutdown(std::net::Shutdown::Write)
            .map_err(|error| format!("VCS broker one-shot control seal failed: {error}"))?;
        self.control_stream
            .set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .map_err(|error| {
                format!("VCS broker control acknowledgement deadline failed: {error}")
            })?;
        let mut acknowledgement = [0_u8; 1];
        self.control_stream
            .read_exact(&mut acknowledgement)
            .map_err(|error| format!("VCS broker control acknowledgement failed: {error}"))?;
        if acknowledgement != [2] {
            return Err("VCS broker control acknowledgement is invalid".to_string());
        }
        self.request_handed_off = true;
        Ok(())
    }

    pub fn read_response(&mut self) -> Result<VcsBrokerResponse, String> {
        self.read_response_with_timeout(std::time::Duration::from_secs(5))
    }

    pub fn read_response_with_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> Result<VcsBrokerResponse, String> {
        if timeout.is_zero() || timeout > std::time::Duration::from_secs(180) {
            return Err("VCS broker response deadline is outside the bounded range".to_string());
        }
        let stream = self.response_stream.as_mut().ok_or_else(|| {
            "VCS broker response channel is unavailable before one-shot handoff".to_string()
        })?;
        stream.set_read_timeout(Some(timeout)).map_err(|error| {
            format!("VCS broker response deadline cannot be installed: {error}")
        })?;
        let mut frame = Vec::new();
        let mut limited = BufReader::new(stream).take((VCS_BROKER_MAX_FRAME_BYTES + 1) as u64);
        limited
            .read_until(b'\n', &mut frame)
            .map_err(|error| format!("VCS broker response read failed: {error}"))?;
        if frame.len() > VCS_BROKER_MAX_FRAME_BYTES {
            return Err(format!(
                "VCS broker response exceeds {VCS_BROKER_MAX_FRAME_BYTES} bytes"
            ));
        }
        if frame.last() != Some(&b'\n') {
            return Err("VCS broker response is incomplete".to_string());
        }
        frame.pop();
        let response: VcsBrokerResponse = serde_json::from_slice(&frame)
            .map_err(|error| format!("VCS broker response is invalid JSON: {error}"))?;
        response.validate()?;
        Ok(response)
    }
}

fn write_broker_response(
    stream: &mut UnixStream,
    response: &VcsBrokerResponse,
) -> Result<(), String> {
    response.validate()?;
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(5)))
        .map_err(|error| format!("VCS broker response deadline cannot be installed: {error}"))?;
    let mut writer = BoundedBrokerWriter::new(stream, VCS_BROKER_MAX_FRAME_BYTES);
    serde_json::to_writer(&mut writer, response)
        .map_err(|error| format!("VCS broker response serialization failed: {error}"))?;
    writer
        .write_all(b"\n")
        .and_then(|_| writer.flush())
        .map_err(|error| format!("VCS broker response write failed closed: {error}"))
}

fn write_broker_control_ack(stream: &mut UnixStream) -> Result<(), String> {
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(5)))
        .map_err(|error| format!("VCS broker control acknowledgement deadline failed: {error}"))?;
    stream
        .write_all(&[2])
        .and_then(|_| stream.flush())
        .map_err(|error| format!("VCS broker control acknowledgement failed: {error}"))
}

impl std::fmt::Debug for VcsBrokerClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerClient")
            .field("verified_server", &self.verified_server)
            .finish_non_exhaustive()
    }
}

struct BoundedBrokerWriter<W> {
    inner: W,
    remaining: usize,
}

impl<W> BoundedBrokerWriter<W> {
    fn new(inner: W, limit: usize) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

impl<W: Write> Write for BoundedBrokerWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "VCS broker frame exceeds its configured bound",
            ));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[derive(Debug)]
pub struct VcsBrokerVault {
    root: PathBuf,
    repositories: PathBuf,
    staging: PathBuf,
    published: PathBuf,
    rewinds: PathBuf,
    executables: PathBuf,
    broker_uid: u32,
    broker_gid: u32,
}

pub struct VcsBrokerProvisioner {
    vault: VcsBrokerVault,
    git: VcsBrokerPinnedExecutable,
    jujutsu: Option<VcsBrokerPinnedExecutable>,
    acceptance_barrier_root: Option<PathBuf>,
}

pub struct VcsBrokerDaemonRuntime {
    server: VcsBrokerServer,
    provisioner: VcsBrokerProvisioner,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcsBrokerDaemonRunReport {
    accepted_connections: u64,
    completed_connections: u64,
    failed_connections: u64,
}

impl VcsBrokerDaemonRunReport {
    pub fn accepted_connections(&self) -> u64 {
        self.accepted_connections
    }

    pub fn completed_connections(&self) -> u64 {
        self.completed_connections
    }

    pub fn failed_connections(&self) -> u64 {
        self.failed_connections
    }
}

impl VcsBrokerDaemonRuntime {
    pub async fn serve_until<F>(
        self,
        pool: &sqlx::PgPool,
        shutdown: F,
    ) -> Result<VcsBrokerDaemonRunReport, String>
    where
        F: std::future::Future<Output = ()>,
    {
        let mut recovery = VcsBrokerRecoverySession::acquire(pool).await?;
        let recovery_report = recovery
            .reconcile_all(&self.provisioner.vault, 1000)
            .await?;
        if recovery_report.reconciliation_required() != 0 {
            return Err(format!(
                "VCS broker startup refused {} ambiguous publication(s)",
                recovery_report.reconciliation_required()
            ));
        }
        drop(recovery);
        self.serve_until_with_admission_hook(pool, shutdown, || {})
            .await
    }

    async fn serve_until_with_admission_hook<F, H>(
        self,
        pool: &sqlx::PgPool,
        shutdown: F,
        mut admitted: H,
    ) -> Result<VcsBrokerDaemonRunReport, String>
    where
        F: std::future::Future<Output = ()>,
        H: FnMut(),
    {
        tokio::pin!(shutdown);
        let mut report = VcsBrokerDaemonRunReport::default();
        let server = std::sync::Arc::new(self.server);
        let provisioner = std::sync::Arc::new(self.provisioner);
        let connection_slots = std::sync::Arc::new(tokio::sync::Semaphore::new(
            VCS_BROKER_MAX_CONCURRENT_CONNECTIONS,
        ));
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                joined = connections.join_next(), if !connections.is_empty() => {
                    let outcome = joined
                        .ok_or_else(|| "VCS broker connection set ended unexpectedly".to_string())?
                        .map_err(|error| format!("VCS broker connection task failed: {error}"))?;
                    record_broker_connection_outcome(&mut report, outcome)?;
                }
                accepted = server.accept_connection() => {
                    let stream = accepted?;
                    report.accepted_connections = report
                        .accepted_connections
                        .checked_add(1)
                        .ok_or_else(|| {
                            "VCS broker daemon connection counter overflowed".to_string()
                        })?;
                    let Ok(slot) = connection_slots.clone().try_acquire_owned() else {
                        drop(stream);
                        report.failed_connections =
                            report.failed_connections.checked_add(1).ok_or_else(|| {
                            "VCS broker daemon failure counter overflowed".to_string()
                        })?;
                        continue;
                    };
                    admitted();
                    let server = server.clone();
                    let provisioner = provisioner.clone();
                    let pool = pool.clone();
                    connections.spawn(async move {
                        let _slot = slot;
                        server
                            .serve_connection(&pool, &provisioner, stream)
                            .await
                    });
                }
            }
        }
        while let Some(joined) = connections.join_next().await {
            let outcome =
                joined.map_err(|error| format!("VCS broker connection task failed: {error}"))?;
            record_broker_connection_outcome(&mut report, outcome)?;
        }
        Ok(report)
    }
}

fn record_broker_connection_outcome(
    report: &mut VcsBrokerDaemonRunReport,
    outcome: Result<(), String>,
) -> Result<(), String> {
    match outcome {
        Ok(()) => {
            report.completed_connections = report
                .completed_connections
                .checked_add(1)
                .ok_or_else(|| "VCS broker daemon completion counter overflowed".to_string())?;
        }
        Err(error) => {
            // Client responses expose only a validated error class. Detailed
            // diagnostics stay on service stderr.
            eprintln!("VCS broker request failed: {error}");
            report.failed_connections = report
                .failed_connections
                .checked_add(1)
                .ok_or_else(|| "VCS broker daemon failure counter overflowed".to_string())?;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerApprovedExecutableConfig {
    source: PathBuf,
    sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerDaemonConfig {
    protocol_version: u16,
    vault_root: PathBuf,
    socket_path: PathBuf,
    broker_uid: u32,
    broker_gid: u32,
    authorized_peer_uid: u32,
    authorized_peer_gid: u32,
    git: VcsBrokerApprovedExecutableConfig,
    jujutsu: Option<VcsBrokerApprovedExecutableConfig>,
    #[serde(default)]
    acceptance_barrier_root: Option<PathBuf>,
}

impl VcsBrokerDaemonConfig {
    pub fn load(path: &Path, broker_uid: u32, broker_gid: u32) -> Result<Self, String> {
        Self::load_inner(path, broker_uid, broker_gid, || {})
    }

    #[cfg(test)]
    fn load_with_parse_hook<F>(
        path: &Path,
        broker_uid: u32,
        broker_gid: u32,
        parse_hook: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(),
    {
        Self::load_inner(path, broker_uid, broker_gid, parse_hook)
    }

    fn load_inner<F>(
        path: &Path,
        broker_uid: u32,
        broker_gid: u32,
        parse_hook: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(),
    {
        if !path.is_absolute() {
            return Err("VCS broker daemon config path must be absolute".to_string());
        }
        let parent = path
            .parent()
            .ok_or_else(|| "VCS broker daemon config parent is unavailable".to_string())?;
        let file_name = path
            .file_name()
            .ok_or_else(|| "VCS broker daemon config filename is unavailable".to_string())?;
        let parent_handle = open_broker_directory(parent, "daemon config parent")?;
        let parent_before = parent_handle.metadata().map_err(|error| {
            format!("VCS broker daemon config parent identity is unavailable: {error}")
        })?;
        if parent_before.uid() != broker_uid || parent_before.gid() != broker_gid {
            return Err("VCS broker daemon config parent ownership is invalid".to_string());
        }
        if parent_before.mode() & 0o7777 != 0o700 {
            return Err("VCS broker daemon config parent must have mode 0700".to_string());
        }
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("VCS broker daemon config is unavailable: {error}"))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err("VCS broker daemon config must be a non-symlink regular file".to_string());
        }
        if metadata.uid() != broker_uid || metadata.gid() != broker_gid {
            return Err("VCS broker daemon config ownership is invalid".to_string());
        }
        if metadata.mode() & 0o7777 != 0o600 {
            return Err("VCS broker daemon config must have mode 0600".to_string());
        }
        let encoded_name = std::ffi::CString::new(file_name.as_bytes())
            .map_err(|_| "VCS broker daemon config filename contains NUL".to_string())?;
        let descriptor = unsafe {
            libc::openat(
                parent_handle.as_raw_fd(),
                encoded_name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(format!(
                "VCS broker daemon config cannot be opened safely: {}",
                std::io::Error::last_os_error()
            ));
        }
        let file = unsafe { std::fs::File::from_raw_fd(descriptor) };
        let opened = file.metadata().map_err(|error| {
            format!("VCS broker daemon config identity is unavailable: {error}")
        })?;
        if !opened.is_file()
            || opened.dev() != metadata.dev()
            || opened.ino() != metadata.ino()
            || opened.uid() != broker_uid
            || opened.gid() != broker_gid
            || opened.mode() & 0o7777 != 0o600
        {
            return Err("VCS broker daemon config identity changed before parsing".to_string());
        }

        parse_hook();
        let config: Self = serde_json::from_reader(&file)
            .map_err(|error| format!("VCS broker daemon config schema is invalid: {error}"))?;
        config.validate(broker_uid, broker_gid)?;

        let parent_after = parent_handle.metadata().map_err(|error| {
            format!("VCS broker daemon config parent cannot be revalidated: {error}")
        })?;
        let visible = std::fs::symlink_metadata(path).map_err(|error| {
            format!("VCS broker daemon config cannot be revalidated after parsing: {error}")
        })?;
        let visible_parent = std::fs::symlink_metadata(parent).map_err(|error| {
            format!("VCS broker daemon config parent cannot be revalidated: {error}")
        })?;
        if parent_after.dev() != parent_before.dev()
            || parent_after.ino() != parent_before.ino()
            || parent_after.ctime() != parent_before.ctime()
            || parent_after.ctime_nsec() != parent_before.ctime_nsec()
            || visible_parent.file_type().is_symlink()
            || visible_parent.dev() != parent_after.dev()
            || visible_parent.ino() != parent_after.ino()
            || visible_parent.uid() != parent_after.uid()
            || visible_parent.gid() != parent_after.gid()
            || visible_parent.mode() & 0o7777 != 0o700
            || visible.file_type().is_symlink()
            || visible.dev() != opened.dev()
            || visible.ino() != opened.ino()
            || visible.uid() != opened.uid()
            || visible.gid() != opened.gid()
            || visible.mode() & 0o7777 != opened.mode() & 0o7777
        {
            return Err("VCS broker daemon config identity changed while parsing".to_string());
        }
        Ok(config)
    }

    fn validate(&self, broker_uid: u32, broker_gid: u32) -> Result<(), String> {
        if self.protocol_version != VCS_BROKER_PROTOCOL_VERSION {
            return Err("VCS broker daemon config protocol version is unsupported".to_string());
        }
        if self.broker_uid != broker_uid || self.broker_gid != broker_gid {
            return Err(
                "VCS broker daemon config service identity does not match its owner".to_string(),
            );
        }
        validate_daemon_config_path(&self.vault_root, "vault root")?;
        validate_daemon_config_path(&self.socket_path, "socket path")?;
        if self.vault_root == self.socket_path {
            return Err("VCS broker daemon vault and socket paths must be distinct".to_string());
        }
        validate_approved_executable_config(&self.git, "Git")?;
        if let Some(jujutsu) = &self.jujutsu {
            validate_approved_executable_config(jujutsu, "Jujutsu")?;
        }
        if let Some(root) = &self.acceptance_barrier_root {
            validate_daemon_config_path(root, "acceptance barrier root")?;
            validate_private_broker_directory(
                root,
                self.broker_uid,
                self.broker_gid,
                "acceptance barrier root",
            )?;
        }
        Ok(())
    }

    pub fn build_runtime(self) -> Result<VcsBrokerDaemonRuntime, String> {
        let vault = VcsBrokerVault::open(&self.vault_root, self.broker_uid, self.broker_gid)?;
        let git = vault.open_or_pin_executable(
            VcsBrokerExecutableKind::Git,
            &self.git.source,
            &self.git.sha256,
        )?;
        let jujutsu = self
            .jujutsu
            .as_ref()
            .map(|executable| {
                vault.open_or_pin_executable(
                    VcsBrokerExecutableKind::Jujutsu,
                    &executable.source,
                    &executable.sha256,
                )
            })
            .transpose()?;
        let mut provisioner = VcsBrokerProvisioner::new(vault, git, jujutsu)?;
        provisioner.acceptance_barrier_root = self.acceptance_barrier_root;
        let peer_policy =
            VcsBrokerPeerPolicy::new(self.authorized_peer_uid, self.authorized_peer_gid)?;
        prepare_daemon_socket_for_bind(&self.socket_path, self.broker_uid, self.broker_gid)?;
        let server = VcsBrokerServer::bind(
            &self.socket_path,
            self.broker_uid,
            self.broker_gid,
            peer_policy,
        )?;
        Ok(VcsBrokerDaemonRuntime {
            server,
            provisioner,
        })
    }

    pub fn vault_root(&self) -> &Path {
        &self.vault_root
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn broker_uid(&self) -> u32 {
        self.broker_uid
    }

    pub fn broker_gid(&self) -> u32 {
        self.broker_gid
    }

    pub fn authorized_peer_uid(&self) -> u32 {
        self.authorized_peer_uid
    }

    pub fn authorized_peer_gid(&self) -> u32 {
        self.authorized_peer_gid
    }

    pub fn git_source(&self) -> &Path {
        &self.git.source
    }

    pub fn git_digest(&self) -> &str {
        &self.git.sha256
    }

    pub fn jujutsu(&self) -> Option<&VcsBrokerApprovedExecutableConfig> {
        self.jujutsu.as_ref()
    }
}

fn prepare_daemon_socket_for_bind(
    socket: &Path,
    broker_uid: u32,
    broker_gid: u32,
) -> Result<(), String> {
    let observed = match std::fs::symlink_metadata(socket) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(format!(
                "VCS broker restart socket cannot be inspected: {error}"
            ));
        }
    };
    let parent = socket
        .parent()
        .ok_or_else(|| "VCS broker restart socket parent is unavailable".to_string())?;
    let parent_handle = open_broker_directory(parent, "restart socket parent")?;
    let parent_identity = parent_handle
        .metadata()
        .map_err(|error| format!("VCS broker restart socket parent identity failed: {error}"))?;
    if parent_identity.uid() != broker_uid
        || parent_identity.gid() != broker_gid
        || parent_identity.mode() & 0o7777 != 0o710
    {
        return Err("VCS broker restart socket parent identity is invalid".to_string());
    }
    if !observed.file_type().is_socket()
        || observed.file_type().is_symlink()
        || observed.uid() != broker_uid
        || observed.gid() != broker_gid
        || observed.mode() & 0o7777 != 0o660
    {
        return Err("VCS broker restart endpoint is not an exact broker socket".to_string());
    }
    match UnixStream::connect(socket) {
        Ok(_) => {
            return Err(
                "VCS broker restart refused to replace an active broker socket".to_string(),
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {}
        Err(error) => {
            return Err(format!(
                "VCS broker restart socket liveness is ambiguous: {error}"
            ));
        }
    }
    let visible_parent = std::fs::symlink_metadata(parent)
        .map_err(|error| format!("VCS broker restart socket parent recheck failed: {error}"))?;
    let visible_socket = std::fs::symlink_metadata(socket)
        .map_err(|error| format!("VCS broker restart socket recheck failed: {error}"))?;
    if visible_parent.file_type().is_symlink()
        || visible_parent.dev() != parent_identity.dev()
        || visible_parent.ino() != parent_identity.ino()
        || visible_socket.file_type().is_symlink()
        || !visible_socket.file_type().is_socket()
        || visible_socket.dev() != observed.dev()
        || visible_socket.ino() != observed.ino()
        || visible_socket.uid() != observed.uid()
        || visible_socket.gid() != observed.gid()
        || visible_socket.mode() & 0o7777 != observed.mode() & 0o7777
    {
        return Err("VCS broker restart socket identity changed during liveness check".to_string());
    }
    let socket_name = direct_child_c_string(socket, parent, "restart socket")?;
    if unsafe { libc::unlinkat(parent_handle.as_raw_fd(), socket_name.as_ptr(), 0) } != 0 {
        return Err(format!(
            "VCS broker stale socket cannot be removed safely: {}",
            std::io::Error::last_os_error()
        ));
    }
    parent_handle
        .sync_all()
        .map_err(|error| format!("VCS broker restart socket parent sync failed: {error}"))?;
    if std::fs::symlink_metadata(socket).is_ok() {
        return Err("VCS broker stale socket remained after exact removal".to_string());
    }
    Ok(())
}

impl VcsBrokerApprovedExecutableConfig {
    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn digest(&self) -> &str {
        &self.sha256
    }
}

fn validate_daemon_config_path(path: &Path, label: &str) -> Result<(), String> {
    if !path.is_absolute() || path == Path::new("/") || path.file_name().is_none() {
        return Err(format!(
            "VCS broker daemon {label} must be an absolute non-root path"
        ));
    }
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::CurDir | std::path::Component::ParentDir
        )
    }) {
        return Err(format!(
            "VCS broker daemon {label} must be lexically normalized"
        ));
    }
    Ok(())
}

fn validate_approved_executable_config(
    executable: &VcsBrokerApprovedExecutableConfig,
    label: &str,
) -> Result<(), String> {
    validate_daemon_config_path(&executable.source, &format!("{label} executable"))?;
    if executable.sha256.len() != 64
        || !executable
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!(
            "VCS broker daemon {label} digest must be 64 lowercase hexadecimal characters"
        ));
    }
    Ok(())
}

impl VcsBrokerProvisioner {
    pub fn new(
        vault: VcsBrokerVault,
        git: VcsBrokerPinnedExecutable,
        jujutsu: Option<VcsBrokerPinnedExecutable>,
    ) -> Result<Self, String> {
        if git.kind != VcsBrokerExecutableKind::Git {
            return Err("VCS broker provisioner requires the pinned Git executable".to_string());
        }
        git.verify()?;
        if let Some(executable) = &jujutsu {
            if executable.kind != VcsBrokerExecutableKind::Jujutsu {
                return Err(
                    "VCS broker provisioner Jujutsu slot has the wrong executable kind".to_string(),
                );
            }
            executable.verify()?;
        }
        Ok(Self {
            vault,
            git,
            jujutsu,
            acceptance_barrier_root: None,
        })
    }

    async fn acceptance_barrier(&self, request_id: Uuid, phase: &str) -> Result<(), String> {
        let Some(root) = &self.acceptance_barrier_root else {
            return Ok(());
        };
        if !matches!(
            phase,
            "admitted" | "pre_spawn" | "pre_publish" | "pre_result"
        ) {
            return Err("VCS broker acceptance barrier phase is invalid".to_string());
        }
        let stem = format!("{request_id}.{phase}");
        let reached = root.join(format!("{stem}.reached"));
        let release = root.join(format!("{stem}.release"));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&reached)
            .and_then(|file| file.sync_all())
            .map_err(|error| {
                format!("VCS broker acceptance barrier cannot be recorded: {error}")
            })?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::fs::symlink_metadata(&release).is_err() {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "VCS broker acceptance barrier timed out at {phase}"
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        Ok(())
    }

    pub async fn provision(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerResponse, String> {
        let operation = envelope.request.operation;
        match operation {
            VcsBrokerOperation::ProvisionWorkspace => {
                self.provision_workspace(pool, envelope).await
            }
            VcsBrokerOperation::CheckpointRewind {
                snapshot_id,
                phase_boundary,
            } => {
                self.checkpoint_rewind(pool, envelope, snapshot_id, phase_boundary)
                    .await
            }
            VcsBrokerOperation::RestoreRewind { snapshot_id } => {
                self.restore_rewind(pool, envelope, snapshot_id).await
            }
        }
    }

    async fn provision_workspace(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerResponse, String> {
        if envelope.authorization.request_id != envelope.request.request_id {
            return Err("VCS broker authorization does not match the request".to_string());
        }
        let _workspace_lock = acquire_broker_workspace_lock(pool, &envelope).await?;
        if let Some(response) =
            replay_or_reject_existing_broker_provision(pool, &self.vault, &envelope).await?
        {
            return Ok(response);
        }
        self.acceptance_barrier(envelope.request.request_id, "admitted")
            .await?;
        let source = resolve_broker_repository_source(pool, &envelope).await?;
        let source_handle = open_broker_repository_source(&source)?;
        let workspace = self.vault.prepare_private_workspace(&envelope)?;
        if let Err(error) = self
            .vault
            .import_repository_snapshot(&source_handle, &workspace)
        {
            self.vault.remove_completed_stage(&workspace)?;
            return Err(error);
        }
        self.acceptance_barrier(envelope.request.request_id, "pre_spawn")
            .await?;
        let snapshot = match envelope.request.authorization().backend {
            VcsBackendKind::Git => {
                match initialize_pinned_git_workspace(&self.git, &workspace).await {
                    Ok(initialized) => initialized.verified_snapshot(),
                    Err(error) => {
                        self.vault.remove_completed_stage(&workspace)?;
                        return Err(error);
                    }
                }
            }
            VcsBackendKind::Jujutsu => {
                let executable = match self.jujutsu.as_ref() {
                    Some(executable) => executable,
                    None => {
                        self.vault.remove_completed_stage(&workspace)?;
                        return Err("VCS broker Jujutsu executable is not configured; fallback is forbidden".to_string());
                    }
                };
                match initialize_pinned_jj_workspace(executable, &workspace).await {
                    Ok(initialized) => initialized.verified_snapshot(),
                    Err(error) => {
                        self.vault.remove_completed_stage(&workspace)?;
                        return Err(error);
                    }
                }
            }
        };
        self.acceptance_barrier(envelope.request.request_id, "pre_publish")
            .await?;
        let receipt = match publish_initial_content_governed(
            pool,
            &self.vault,
            &envelope,
            &workspace,
            &snapshot,
        )
        .await
        {
            Ok(receipt) => receipt,
            Err(error) => {
                if classify_broker_provision(pool, &envelope).await?.is_none() {
                    self.vault.remove_completed_stage(&workspace)?;
                }
                return Err(error);
            }
        };
        self.vault.remove_completed_stage(&workspace)?;
        self.acceptance_barrier(envelope.request.request_id, "pre_result")
            .await?;
        let workspace_slug = workspace
            .published_root
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "VCS broker workspace slug is unavailable".to_string())?;
        VcsBrokerResponse::success(
            envelope.request.request_id,
            workspace_slug,
            receipt.content_digest(),
            receipt.vcs_commit_id(),
            receipt.vcs_change_id(),
        )
    }

    async fn checkpoint_rewind(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
        snapshot_id: Uuid,
        phase_boundary: VcsRewindPhaseBoundary,
    ) -> Result<VcsBrokerResponse, String> {
        if envelope.authorization.request_id != envelope.request.request_id {
            return Err("VCS broker authorization does not match the request".to_string());
        }
        let _workspace_lock = acquire_broker_workspace_lock(pool, &envelope).await?;
        let authorization = envelope.request.authorization();
        let repository_generation =
            i64::try_from(authorization.repository_generation).map_err(|_| {
                "VCS broker repository generation exceeds the database range".to_string()
            })?;
        let workspace_generation =
            i64::try_from(authorization.workspace_generation).map_err(|_| {
                "VCS broker workspace generation exceeds the database range".to_string()
            })?;
        let backend = match authorization.backend {
            VcsBackendKind::Git => "git",
            VcsBackendKind::Jujutsu => "jujutsu",
        };
        let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
            authorization.company_id,
            authorization.repository_id,
        );
        let workspace_identity = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            authorization.task_id,
            authorization.run_id,
            &authorization.agent_id,
            authorization.workspace_generation,
        )?;
        let mut transaction = pool
            .begin()
            .await
            .map_err(|error| format!("VCS rewind snapshot lookup failed: {error}"))?;
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *transaction)
            .await
            .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
        let (vcs_commit_id, vcs_change_id): (String, Option<String>) = sqlx::query_as(
            r#"SELECT vcs_commit_id, vcs_change_id
                 FROM company_vcs_broker_current_workspace_snapshot(
                   $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
        )
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(backend)
        .bind(workspace_identity.slug())
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| format!("VCS rewind base snapshot is unavailable: {error}"))?;
        transaction
            .commit()
            .await
            .map_err(|error| format!("VCS rewind base snapshot lookup was ambiguous: {error}"))?;

        let artifact = self
            .vault
            .checkpoint_rewind_artifact(&envelope, snapshot_id)?;
        let mut transaction = pool
            .begin()
            .await
            .map_err(|error| format!("VCS rewind ledger transaction failed: {error}"))?;
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *transaction)
            .await
            .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
        sqlx::query(
            r#"SELECT company_vcs_broker_record_rewind(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)"#,
        )
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(snapshot_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(backend)
        .bind(workspace_identity.slug())
        .bind(phase_boundary.as_str())
        .bind(artifact.content_digest())
        .bind(artifact.artifact_key())
        .bind(&vcs_commit_id)
        .bind(&vcs_change_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS rewind proof could not be persisted: {error}"))?;
        transaction
            .commit()
            .await
            .map_err(|error| format!("VCS rewind proof commit was ambiguous: {error}"))?;
        VcsBrokerResponse::success(
            envelope.request.request_id,
            workspace_identity.slug(),
            artifact.content_digest(),
            &vcs_commit_id,
            vcs_change_id.as_deref(),
        )
    }

    async fn restore_rewind(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
        snapshot_id: Uuid,
    ) -> Result<VcsBrokerResponse, String> {
        if envelope.authorization.request_id != envelope.request.request_id {
            return Err("VCS broker authorization does not match the request".to_string());
        }
        let _workspace_lock = acquire_broker_workspace_lock(pool, &envelope).await?;
        let authorization = envelope.request.authorization();
        let repository_generation =
            i64::try_from(authorization.repository_generation).map_err(|_| {
                "VCS broker repository generation exceeds the database range".to_string()
            })?;
        let workspace_generation =
            i64::try_from(authorization.workspace_generation).map_err(|_| {
                "VCS broker workspace generation exceeds the database range".to_string()
            })?;
        let backend = match authorization.backend {
            VcsBackendKind::Git => "git",
            VcsBackendKind::Jujutsu => "jujutsu",
        };
        let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
            authorization.company_id,
            authorization.repository_id,
        );
        let workspace_identity = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            authorization.task_id,
            authorization.run_id,
            &authorization.agent_id,
            authorization.workspace_generation,
        )?;
        let mut transaction = pool
            .begin()
            .await
            .map_err(|error| format!("VCS rewind resolution transaction failed: {error}"))?;
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *transaction)
            .await
            .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
        let (content_digest, artifact_key, vcs_commit_id, vcs_change_id, _phase_boundary): (
            String,
            String,
            String,
            Option<String>,
            String,
        ) = sqlx::query_as(
            r#"SELECT content_digest, artifact_key, vcs_commit_id, vcs_change_id, phase_boundary
                 FROM company_vcs_broker_resolve_rewind(
                   $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
        )
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(snapshot_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(backend)
        .bind(workspace_identity.slug())
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| format!("VCS rewind authorization failed: {error}"))?;
        if artifact_key != format!("rewind-{}", snapshot_id.simple()) {
            return Err("VCS rewind ledger artifact identity is invalid".to_string());
        }
        let workspace =
            self.vault
                .stage_rewind_artifact(&envelope, snapshot_id, &content_digest)?;
        let verified_snapshot = VcsBrokerVerifiedSnapshot {
            backend: authorization.backend,
            commit_id: vcs_commit_id,
            change_id: vcs_change_id,
        };
        let receipt = match publish_successor_content_governed(
            pool,
            &self.vault,
            &envelope,
            &workspace,
            &verified_snapshot,
        )
        .await
        {
            Ok(receipt) => receipt,
            Err(error) => {
                if classify_broker_provision(pool, &envelope).await?.is_none() {
                    self.vault.remove_completed_stage(&workspace)?;
                }
                return Err(error);
            }
        };
        self.vault.remove_completed_stage(&workspace)?;
        sqlx::query("SELECT company_vcs_broker_complete_rewind($1,$2,$3,$4)")
            .bind(authorization.company_id)
            .bind(snapshot_id)
            .bind("vcs-broker")
            .bind(receipt.content_digest())
            .execute(&mut *transaction)
            .await
            .map_err(|error| format!("VCS rewind governance receipt failed: {error}"))?;
        transaction.commit().await.map_err(|error| {
            format!("VCS rewind governance receipt commit was ambiguous: {error}")
        })?;
        VcsBrokerResponse::success(
            envelope.request.request_id,
            workspace_identity.slug(),
            receipt.content_digest(),
            receipt.vcs_commit_id(),
            receipt.vcs_change_id(),
        )
    }
}

#[derive(Debug)]
pub struct VcsBrokerPrivateWorkspace {
    request_id: Uuid,
    backend: VcsBackendKind,
    repository_root: PathBuf,
    stage_root: PathBuf,
    metadata_root: PathBuf,
    worktree_root: PathBuf,
    published_root: PathBuf,
}

#[derive(Debug)]
pub struct VcsBrokerPublicationReceipt {
    published_root: PathBuf,
    retired_root: PathBuf,
    published_inode: u64,
    retired_inode: u64,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
}

#[derive(Debug)]
pub struct VcsBrokerInitialPublicationReceipt {
    published_root: PathBuf,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcsBrokerRewindArtifactReceipt {
    snapshot_id: Uuid,
    artifact_key: String,
    content_digest: String,
}

impl VcsBrokerRewindArtifactReceipt {
    pub fn snapshot_id(&self) -> Uuid {
        self.snapshot_id
    }

    pub fn artifact_key(&self) -> &str {
        &self.artifact_key
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }
}

impl VcsBrokerInitialPublicationReceipt {
    pub fn published_root(&self) -> &Path {
        &self.published_root
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    pub fn vcs_commit_id(&self) -> &str {
        &self.vcs_commit_id
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }
}

#[derive(Clone, Debug)]
pub struct VcsBrokerVerifiedSnapshot {
    backend: VcsBackendKind,
    commit_id: String,
    change_id: Option<String>,
}

struct VcsBrokerPreparedSuccessor {
    publication_directory: std::fs::File,
    prepared_root: PathBuf,
    retired_root: PathBuf,
    published_name: std::ffi::CString,
    prepared_name: std::ffi::CString,
    retired_name: std::ffi::CString,
    predecessor_device: u64,
    predecessor_inode: u64,
    successor_device: u64,
    successor_inode: u64,
    content_digest: String,
    snapshot: VcsBrokerVerifiedSnapshot,
}

struct VcsBrokerPreparedInitial {
    publication_directory: std::fs::File,
    prepared_root: PathBuf,
    published_name: std::ffi::CString,
    prepared_name: std::ffi::CString,
    successor_device: u64,
    successor_inode: u64,
    content_digest: String,
    snapshot: VcsBrokerVerifiedSnapshot,
}

/// Evidence of a materialized copy-on-write workspace clone: its governed slug,
/// the backend that served it, the content digest (proven equal to the parent
/// snapshot), and the published clone's device/inode identity. The
/// capability-scoped ledger-registration slice consumes this to record the clone
/// lineage + backend receipt.
#[derive(Clone, Debug)]
pub struct VcsBrokerCloneReceipt {
    clone_slug: String,
    backend: WorkspaceCloneBackend,
    content_digest: String,
    device: u64,
    inode: u64,
}

impl VcsBrokerCloneReceipt {
    /// The governed published slug of the materialized clone.
    pub fn clone_slug(&self) -> &str {
        &self.clone_slug
    }

    /// The copy-on-write backend that served the clone.
    pub fn backend(&self) -> WorkspaceCloneBackend {
        self.backend
    }

    /// The clone's content digest, proven equal to the parent snapshot's.
    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    /// Device identity of the published clone (successor lineage for the ledger).
    pub fn device(&self) -> u64 {
        self.device
    }

    /// Inode identity of the published clone (successor lineage for the ledger).
    pub fn inode(&self) -> u64 {
        self.inode
    }
}

/// A governed request to provision an isolated copy-on-write clone of a parent
/// published workspace. The identity fields are the CLONE's own scope — its
/// agent, generation, and slug — under which the caller (the orchestrator
/// forking the subagent) has already issued a capability; the ledger
/// registration asserts it and never creates it.
#[derive(Clone, Debug)]
pub struct VcsBrokerCloneRequest {
    pub capability_hash: String,
    pub company_id: Uuid,
    pub repository_id: Uuid,
    pub repository_generation: u64,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub agent_id: String,
    pub generation: u64,
    pub backend: VcsBackendKind,
    pub parent_slug: String,
    pub clone_slug: String,
    pub force_fallback: bool,
}

struct VcsBrokerPreparedClone {
    publication_directory: std::fs::File,
    prepared_root: PathBuf,
    clone_name: std::ffi::CString,
    prepared_name: std::ffi::CString,
    clone_slug: String,
    backend: WorkspaceCloneBackend,
    content_digest: String,
    successor_device: u64,
    successor_inode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VcsBrokerPublicationFault {
    None,
    #[cfg(test)]
    BeforeSwap,
    #[cfg(test)]
    AfterSwap,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct VcsBrokerPublicationIntent {
    version: u16,
    request_id: Uuid,
    predecessor_device: u64,
    predecessor_inode: u64,
    successor_device: u64,
    successor_inode: u64,
    content_digest: String,
    backend: VcsBackendKind,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
}

impl VcsBrokerPublicationReceipt {
    pub fn published_root(&self) -> &Path {
        &self.published_root
    }

    pub fn retired_root(&self) -> &Path {
        &self.retired_root
    }

    pub fn published_inode(&self) -> u64 {
        self.published_inode
    }

    pub fn retired_inode(&self) -> u64 {
        self.retired_inode
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    pub fn vcs_commit_id(&self) -> &str {
        &self.vcs_commit_id
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsBrokerExecutableKind {
    Git,
    Jujutsu,
}

pub struct VcsBrokerPinnedExecutable {
    kind: VcsBrokerExecutableKind,
    path: PathBuf,
    file: std::fs::File,
    device: u64,
    inode: u64,
    digest: String,
    broker_uid: u32,
    broker_gid: u32,
}

#[derive(Debug)]
pub struct VcsBrokerGitWorkspace {
    git_dir: PathBuf,
    index_file: PathBuf,
    head_id: String,
}

#[derive(Debug)]
pub struct VcsBrokerJujutsuWorkspace {
    store_root: PathBuf,
    commit_id: String,
    change_id: String,
}

impl VcsBrokerGitWorkspace {
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn index_file(&self) -> &Path {
        &self.index_file
    }

    pub fn head_id(&self) -> &str {
        &self.head_id
    }

    pub fn verified_snapshot(&self) -> VcsBrokerVerifiedSnapshot {
        VcsBrokerVerifiedSnapshot {
            backend: VcsBackendKind::Git,
            commit_id: self.head_id.clone(),
            change_id: None,
        }
    }
}

impl VcsBrokerJujutsuWorkspace {
    pub fn store_root(&self) -> &Path {
        &self.store_root
    }

    pub fn commit_id(&self) -> &str {
        &self.commit_id
    }

    pub fn change_id(&self) -> &str {
        &self.change_id
    }

    pub fn verified_snapshot(&self) -> VcsBrokerVerifiedSnapshot {
        VcsBrokerVerifiedSnapshot {
            backend: VcsBackendKind::Jujutsu,
            commit_id: self.commit_id.clone(),
            change_id: Some(self.change_id.clone()),
        }
    }
}

impl VcsBrokerPinnedExecutable {
    pub fn kind(&self) -> VcsBrokerExecutableKind {
        self.kind
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn verify(&self) -> Result<(), String> {
        let visible = std::fs::symlink_metadata(&self.path)
            .map_err(|error| format!("VCS broker pinned executable is unavailable: {error}"))?;
        if !visible.is_file()
            || visible.file_type().is_symlink()
            || visible.dev() != self.device
            || visible.ino() != self.inode
            || visible.uid() != self.broker_uid
            || visible.gid() != self.broker_gid
            || visible.mode() & 0o7777 != 0o700
        {
            return Err("VCS broker pinned executable identity changed".to_string());
        }
        let retained = self
            .file
            .metadata()
            .map_err(|error| format!("VCS broker executable descriptor failed: {error}"))?;
        if retained.dev() != self.device || retained.ino() != self.inode {
            return Err("VCS broker pinned executable descriptor identity changed".to_string());
        }
        let digest = digest_open_file(&self.file)?;
        if digest != self.digest {
            return Err("VCS broker pinned executable digest changed".to_string());
        }
        let after = std::fs::symlink_metadata(&self.path)
            .map_err(|error| format!("VCS broker executable recheck failed: {error}"))?;
        if after.dev() != self.device || after.ino() != self.inode {
            return Err("VCS broker pinned executable identity changed".to_string());
        }
        Ok(())
    }
}

impl std::fmt::Debug for VcsBrokerPinnedExecutable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerPinnedExecutable")
            .field("kind", &self.kind)
            .field("path", &self.path)
            .field("device", &self.device)
            .field("inode", &self.inode)
            .field("digest", &self.digest)
            .finish_non_exhaustive()
    }
}

impl VcsBrokerPrivateWorkspace {
    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn repository_root(&self) -> &Path {
        &self.repository_root
    }

    pub fn stage_root(&self) -> &Path {
        &self.stage_root
    }

    pub fn metadata_root(&self) -> &Path {
        &self.metadata_root
    }

    pub fn worktree_root(&self) -> &Path {
        &self.worktree_root
    }

    pub fn published_root(&self) -> &Path {
        &self.published_root
    }
}

impl VcsBrokerVault {
    pub fn open(root: &Path, broker_uid: u32, broker_gid: u32) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err("VCS broker vault path must be absolute".to_string());
        }
        validate_private_broker_directory(root, broker_uid, broker_gid, "vault")?;
        let root = root
            .canonicalize()
            .map_err(|error| format!("VCS broker vault cannot be canonicalized: {error}"))?;

        let mut children = Vec::with_capacity(VCS_BROKER_VAULT_CHILDREN.len());
        for name in VCS_BROKER_VAULT_CHILDREN {
            let child = root.join(name);
            validate_private_broker_directory(&child, broker_uid, broker_gid, name)?;
            let canonical = child.canonicalize().map_err(|error| {
                format!("VCS broker {name} directory cannot be canonicalized: {error}")
            })?;
            if canonical.parent() != Some(root.as_path()) {
                return Err(format!(
                    "VCS broker {name} directory is not an exact vault child"
                ));
            }
            children.push(canonical);
        }

        Ok(Self {
            root,
            repositories: children.remove(0),
            staging: children.remove(0),
            published: children.remove(0),
            rewinds: children.remove(0),
            executables: children.remove(0),
            broker_uid,
            broker_gid,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn repositories_root(&self) -> &Path {
        &self.repositories
    }

    pub fn staging_root(&self) -> &Path {
        &self.staging
    }

    pub fn published_root(&self) -> &Path {
        &self.published
    }

    pub fn rewinds_root(&self) -> &Path {
        &self.rewinds
    }

    pub fn executables_root(&self) -> &Path {
        &self.executables
    }

    fn rewind_artifact_path(&self, snapshot_id: Uuid) -> Result<(String, PathBuf), String> {
        if snapshot_id.is_nil() {
            return Err("VCS broker rewind snapshot identity must not be nil".to_string());
        }
        let artifact_key = format!("rewind-{}", snapshot_id.simple());
        Ok((artifact_key.clone(), self.rewinds.join(artifact_key)))
    }

    /// Copies the currently published content into a broker-owned immutable
    /// artifact. The caller supplies only the snapshot identity; the workspace
    /// source path is derived from the authorized envelope inside the vault.
    pub fn checkpoint_rewind_artifact(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
        snapshot_id: Uuid,
    ) -> Result<VcsBrokerRewindArtifactReceipt, String> {
        let workspace = self.private_workspace_paths(envelope)?;
        validate_private_broker_directory(
            &workspace.published_root,
            self.broker_uid,
            self.broker_gid,
            "rewind source workspace",
        )?;
        let (artifact_key, artifact_root) = self.rewind_artifact_path(snapshot_id)?;
        if std::fs::symlink_metadata(&artifact_root).is_ok() {
            return Err("VCS broker rewind artifact already exists".to_string());
        }
        let prepared_root = self
            .rewinds
            .join(format!(".prepare-{}", envelope.request.request_id));
        if std::fs::symlink_metadata(&prepared_root).is_ok() {
            return Err("VCS broker rewind preparation already exists".to_string());
        }
        create_private_broker_directory(
            &prepared_root,
            self.broker_uid,
            self.broker_gid,
            "prepared rewind artifact",
        )?;
        let mut budget = BrokerContentBudget::default();
        if let Err(error) = copy_broker_content_tree(
            &workspace.published_root,
            &workspace.published_root,
            &prepared_root,
            &mut budget,
        ) {
            let _ = std::fs::remove_dir_all(&prepared_root);
            return Err(error);
        }
        sync_directory(&prepared_root)?;
        let content_digest = digest_broker_content_root(&prepared_root)?;
        let rewind_directory = open_broker_directory(&self.rewinds, "rewind artifact parent")?;
        let prepared_name =
            direct_child_c_string(&prepared_root, &self.rewinds, "prepared rewind artifact")?;
        let artifact_name =
            direct_child_c_string(&artifact_root, &self.rewinds, "rewind artifact")?;
        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                rewind_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                rewind_directory.as_raw_fd(),
                artifact_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            let _ = std::fs::remove_dir_all(&prepared_root);
            return Err(format!(
                "VCS broker rewind artifact publication failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err("VCS broker rewind publication requires macOS RENAME_EXCL".to_string());
        sync_directory(&self.rewinds)?;
        validate_private_broker_directory(
            &artifact_root,
            self.broker_uid,
            self.broker_gid,
            "rewind artifact",
        )?;
        if digest_broker_content_root(&artifact_root)? != content_digest {
            return Err("VCS broker rewind artifact digest changed during publication".to_string());
        }
        Ok(VcsBrokerRewindArtifactReceipt {
            snapshot_id,
            artifact_key,
            content_digest,
        })
    }

    /// Materializes an opaque broker artifact into a private staging worktree.
    /// The returned workspace is suitable for the existing governed successor
    /// publication transaction; this method never publishes on its own.
    pub fn stage_rewind_artifact(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
        snapshot_id: Uuid,
        expected_digest: &str,
    ) -> Result<VcsBrokerPrivateWorkspace, String> {
        if expected_digest.len() != 64
            || !expected_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("VCS broker rewind expected digest is invalid".to_string());
        }
        let (_, artifact_root) = self.rewind_artifact_path(snapshot_id)?;
        validate_private_broker_directory(
            &artifact_root,
            self.broker_uid,
            self.broker_gid,
            "rewind artifact",
        )?;
        if digest_broker_content_root(&artifact_root)? != expected_digest {
            return Err(
                "VCS broker rewind artifact digest does not match its ledger proof".to_string(),
            );
        }
        let workspace = self.prepare_private_workspace(envelope)?;
        let mut budget = BrokerContentBudget::default();
        if let Err(error) = copy_broker_content_tree(
            &artifact_root,
            &artifact_root,
            &workspace.worktree_root,
            &mut budget,
        ) {
            let _ = self.remove_completed_stage(&workspace);
            return Err(error);
        }
        sync_directory(&workspace.worktree_root)?;
        if digest_broker_content_root(&workspace.worktree_root)? != expected_digest {
            let _ = self.remove_completed_stage(&workspace);
            return Err("VCS broker staged rewind digest is ambiguous".to_string());
        }
        Ok(workspace)
    }

    fn private_workspace_paths(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerPrivateWorkspace, String> {
        if envelope.authorization.request_id != envelope.request.request_id {
            return Err("VCS broker authorization does not match the request".to_string());
        }
        let authorization = envelope.request.authorization();
        let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
            authorization.company_id,
            authorization.repository_id,
        );
        let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            authorization.task_id,
            authorization.run_id,
            &authorization.agent_id,
            authorization.workspace_generation,
        )?;
        let mut repository_hasher = Sha256::new();
        repository_hasher.update(authorization.company_id.as_bytes());
        repository_hasher.update(authorization.repository_id.as_bytes());
        repository_hasher.update(authorization.repository_generation.to_be_bytes());
        repository_hasher.update(match authorization.backend {
            VcsBackendKind::Git => b"git".as_slice(),
            VcsBackendKind::Jujutsu => b"jujutsu".as_slice(),
        });
        let repository_root = self
            .repositories
            .join(format!("repository-{:x}", repository_hasher.finalize()));
        let stage_root = self
            .staging
            .join(format!("stage-{}", envelope.request.request_id));
        let published_root = self.published.join(workspace.slug());
        let metadata_root = stage_root.join("metadata");
        let worktree_root = stage_root.join("worktree");
        Ok(VcsBrokerPrivateWorkspace {
            request_id: envelope.request.request_id,
            backend: authorization.backend,
            repository_root,
            stage_root,
            metadata_root,
            worktree_root,
            published_root,
        })
    }

    pub fn prepare_private_workspace(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerPrivateWorkspace, String> {
        let workspace = self.private_workspace_paths(envelope)?;
        let stage_root = &workspace.stage_root;
        if std::fs::symlink_metadata(&stage_root).is_ok() {
            return Err("VCS broker staging entry already exists".to_string());
        }
        let staging_entries = std::fs::read_dir(&self.staging)
            .map_err(|error| format!("VCS broker staging quota cannot be read: {error}"))?
            .count();
        if staging_entries >= VCS_BROKER_MAX_STAGING_ENTRIES {
            return Err("VCS broker staging quota is exhausted".to_string());
        }
        create_private_broker_directory(
            &stage_root,
            self.broker_uid,
            self.broker_gid,
            "staging entry",
        )?;
        create_private_broker_directory(
            &workspace.metadata_root,
            self.broker_uid,
            self.broker_gid,
            "staging metadata",
        )?;
        create_private_broker_directory(
            &workspace.worktree_root,
            self.broker_uid,
            self.broker_gid,
            "staging worktree",
        )?;
        Ok(workspace)
    }

    fn remove_completed_stage(&self, workspace: &VcsBrokerPrivateWorkspace) -> Result<(), String> {
        self.remove_stage_path(&workspace.stage_root)
    }

    fn remove_stage_path(&self, stage_root: &Path) -> Result<(), String> {
        if stage_root.parent() != Some(self.staging.as_path()) {
            return Err("VCS broker cleanup stage does not belong to this vault".to_string());
        }
        match std::fs::symlink_metadata(stage_root) {
            Ok(_) => validate_private_broker_directory(
                stage_root,
                self.broker_uid,
                self.broker_gid,
                "cleanup staging entry",
            )?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("VCS broker cleanup metadata failed: {error}")),
        }
        std::fs::remove_dir_all(stage_root)
            .map_err(|error| format!("VCS broker staging cleanup failed: {error}"))?;
        sync_directory(&self.staging)
    }

    #[cfg(test)]
    pub fn publish_content_verified(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
    ) -> Result<VcsBrokerInitialPublicationReceipt, String> {
        self.publish_initial_content_inner(workspace, snapshot)
    }

    #[cfg(test)]
    fn publish_content(&self, workspace: &VcsBrokerPrivateWorkspace) -> Result<PathBuf, String> {
        let snapshot = verified_git_snapshot_for_test(&"e".repeat(40));
        Ok(self
            .publish_initial_content_inner(workspace, &snapshot)?
            .published_root)
    }

    #[cfg(test)]
    fn publish_initial_content_inner(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
    ) -> Result<VcsBrokerInitialPublicationReceipt, String> {
        let prepared = self.prepare_initial_content(workspace, snapshot)?;
        self.promote_prepared_initial(workspace, prepared)
    }

    fn prepare_initial_content(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
    ) -> Result<VcsBrokerPreparedInitial, String> {
        validate_broker_publication_snapshot(workspace, snapshot)?;
        if workspace.stage_root.parent() != Some(self.staging.as_path())
            || workspace.repository_root.parent() != Some(self.repositories.as_path())
            || workspace.published_root.parent() != Some(self.published.as_path())
            || workspace.metadata_root.parent() != Some(workspace.stage_root.as_path())
            || workspace.worktree_root.parent() != Some(workspace.stage_root.as_path())
        {
            return Err("VCS broker private workspace does not belong to this vault".to_string());
        }
        validate_private_broker_directory(
            &workspace.stage_root,
            self.broker_uid,
            self.broker_gid,
            "staging entry",
        )?;
        validate_private_broker_directory(
            &workspace.worktree_root,
            self.broker_uid,
            self.broker_gid,
            "staging worktree",
        )?;
        if std::fs::symlink_metadata(&workspace.published_root).is_ok() {
            return Err("VCS broker published workspace already exists".to_string());
        }
        let prepared = self
            .published
            .join(format!(".publish-{}", workspace.request_id));
        if std::fs::symlink_metadata(&prepared).is_ok() {
            return Err("VCS broker prepared publication already exists".to_string());
        }
        create_private_broker_directory(
            &prepared,
            self.broker_uid,
            self.broker_gid,
            "prepared publication",
        )?;
        let mut budget = BrokerContentBudget::default();
        copy_broker_content_tree(
            &workspace.worktree_root,
            &workspace.worktree_root,
            &prepared,
            &mut budget,
        )?;
        sync_directory(&prepared)?;
        let content_digest = digest_broker_content_root(&prepared)?;
        let successor = std::fs::symlink_metadata(&prepared)
            .map_err(|error| format!("VCS broker initial successor identity failed: {error}"))?;
        let publication_directory = open_broker_directory(&self.published, "publication parent")?;
        let published_name = direct_child_c_string(
            &workspace.published_root,
            &self.published,
            "published workspace",
        )?;
        let prepared_name =
            direct_child_c_string(&prepared, &self.published, "prepared publication")?;
        Ok(VcsBrokerPreparedInitial {
            publication_directory,
            prepared_root: prepared,
            published_name,
            prepared_name,
            successor_device: successor.dev(),
            successor_inode: successor.ino(),
            content_digest,
            snapshot: snapshot.clone(),
        })
    }

    fn promote_prepared_initial(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        prepared: VcsBrokerPreparedInitial,
    ) -> Result<VcsBrokerInitialPublicationReceipt, String> {
        let VcsBrokerPreparedInitial {
            publication_directory,
            prepared_root,
            published_name,
            prepared_name,
            successor_device,
            successor_inode,
            content_digest,
            snapshot,
        } = prepared;
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker publication parent recheck failed: {error}"))?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker publication parent descriptor failed: {error}"))?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            return Err("VCS broker publication parent identity changed before rename".to_string());
        }
        if std::fs::symlink_metadata(&workspace.published_root).is_ok() {
            return Err("VCS broker initial publication target appeared before rename".to_string());
        }
        let successor = std::fs::symlink_metadata(&prepared_root)
            .map_err(|error| format!("VCS broker initial successor recheck failed: {error}"))?;
        if successor.dev() != successor_device || successor.ino() != successor_inode {
            return Err("VCS broker initial successor identity changed before rename".to_string());
        }
        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                publication_directory.as_raw_fd(),
                published_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            return Err(format!(
                "VCS broker initial exclusive publication failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err("VCS broker initial publication requires macOS RENAME_EXCL".to_string());
        sync_directory(&self.published)?;
        validate_private_broker_directory(
            &workspace.published_root,
            self.broker_uid,
            self.broker_gid,
            "published workspace",
        )?;
        let published = std::fs::symlink_metadata(&workspace.published_root)
            .map_err(|error| format!("VCS broker published initial identity failed: {error}"))?;
        if published.dev() != successor_device || published.ino() != successor_inode {
            return Err("VCS broker published initial identity is ambiguous".to_string());
        }
        Ok(VcsBrokerInitialPublicationReceipt {
            published_root: workspace.published_root.clone(),
            content_digest,
            vcs_commit_id: snapshot.commit_id,
            vcs_change_id: snapshot.change_id,
        })
    }

    /// Provisions an isolated copy-on-write clone of an existing published
    /// workspace under the governed `published/` root. The clone is a faithful
    /// snapshot of its parent (digest-verified), lands as a private broker
    /// directory under its own governed slug, and is promoted with the same
    /// exclusive-rename discipline as an initial publication. This is the
    /// filesystem half of governed clone provisioning; capability-scoped ledger
    /// registration of the clone lineage + backend is layered on separately.
    pub fn clone_published_workspace(
        &self,
        parent_slug: &str,
        clone_slug: &str,
        force_fallback: bool,
    ) -> Result<VcsBrokerCloneReceipt, String> {
        let prepared = self.prepare_clone_content(parent_slug, clone_slug, force_fallback)?;
        self.promote_prepared_clone(prepared)
    }

    fn prepare_clone_content(
        &self,
        parent_slug: &str,
        clone_slug: &str,
        force_fallback: bool,
    ) -> Result<VcsBrokerPreparedClone, String> {
        if !is_governed_workspace_slug(parent_slug) {
            return Err("VCS broker clone parent is not a governed workspace slug".to_string());
        }
        if !is_governed_workspace_slug(clone_slug) {
            return Err("VCS broker clone target is not a governed workspace slug".to_string());
        }
        if parent_slug == clone_slug {
            return Err("VCS broker clone slug must differ from its parent".to_string());
        }
        let parent_root = self.published.join(parent_slug);
        validate_private_broker_directory(
            &parent_root,
            self.broker_uid,
            self.broker_gid,
            "clone parent workspace",
        )?;
        let parent_digest = digest_broker_content_root(&parent_root)?;
        let clone_target = self.published.join(clone_slug);
        if std::fs::symlink_metadata(&clone_target).is_ok() {
            return Err("VCS broker clone target workspace already exists".to_string());
        }
        let prepared = self.published.join(format!(".clone-{clone_slug}"));
        if std::fs::symlink_metadata(&prepared).is_ok() {
            return Err("VCS broker prepared clone already exists".to_string());
        }
        // The primitive materializes `prepared` itself (clonefile requires a
        // non-existent destination; the fallback creates it) and re-validates it
        // as a private broker directory.
        let backend = clone_broker_content_tree_cow(
            &parent_root,
            &prepared,
            self.broker_uid,
            self.broker_gid,
            force_fallback,
        )?;
        // A clone must reproduce the parent snapshot exactly, or it is not a
        // faithful isolated copy — tear it down rather than promote a drift.
        let clone_digest = digest_broker_content_root(&prepared)?;
        if clone_digest != parent_digest {
            let _ = std::fs::remove_dir_all(&prepared);
            return Err(format!(
                "VCS broker clone content does not match its parent snapshot (parent {parent_digest}, clone {clone_digest})"
            ));
        }
        sync_directory(&prepared)?;
        let successor = std::fs::symlink_metadata(&prepared)
            .map_err(|error| format!("VCS broker clone successor identity failed: {error}"))?;
        let publication_directory =
            open_broker_directory(&self.published, "clone publication parent")?;
        let clone_name = direct_child_c_string(&clone_target, &self.published, "clone workspace")?;
        let prepared_name = direct_child_c_string(&prepared, &self.published, "prepared clone")?;
        Ok(VcsBrokerPreparedClone {
            publication_directory,
            prepared_root: prepared,
            clone_name,
            prepared_name,
            clone_slug: clone_slug.to_string(),
            backend,
            content_digest: clone_digest,
            successor_device: successor.dev(),
            successor_inode: successor.ino(),
        })
    }

    fn promote_prepared_clone(
        &self,
        prepared: VcsBrokerPreparedClone,
    ) -> Result<VcsBrokerCloneReceipt, String> {
        let VcsBrokerPreparedClone {
            publication_directory,
            prepared_root,
            clone_name,
            prepared_name,
            clone_slug,
            backend,
            content_digest,
            successor_device,
            successor_inode,
        } = prepared;
        let clone_target = self.published.join(&clone_slug);
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker clone parent recheck failed: {error}"))?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker clone parent descriptor failed: {error}"))?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            return Err("VCS broker clone parent identity changed before rename".to_string());
        }
        if std::fs::symlink_metadata(&clone_target).is_ok() {
            return Err("VCS broker clone target appeared before rename".to_string());
        }
        let successor = std::fs::symlink_metadata(&prepared_root)
            .map_err(|error| format!("VCS broker clone successor recheck failed: {error}"))?;
        if successor.dev() != successor_device || successor.ino() != successor_inode {
            return Err("VCS broker clone successor identity changed before rename".to_string());
        }
        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                publication_directory.as_raw_fd(),
                clone_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            return Err(format!(
                "VCS broker clone exclusive publication failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err("VCS broker clone publication requires macOS RENAME_EXCL".to_string());
        sync_directory(&self.published)?;
        validate_private_broker_directory(
            &clone_target,
            self.broker_uid,
            self.broker_gid,
            "clone workspace",
        )?;
        let published = std::fs::symlink_metadata(&clone_target)
            .map_err(|error| format!("VCS broker published clone identity failed: {error}"))?;
        if published.dev() != successor_device || published.ino() != successor_inode {
            return Err("VCS broker published clone identity is ambiguous".to_string());
        }
        Ok(VcsBrokerCloneReceipt {
            clone_slug,
            backend,
            content_digest,
            device: successor_device,
            inode: successor_inode,
        })
    }

    /// Tears down a governed published workspace — e.g. a clone whose ledger
    /// registration failed — so no ungoverned artifact is left behind. Idempotent
    /// (a missing target is a no-op) and refuses a non-governed slug.
    pub fn remove_published_workspace(&self, slug: &str) -> Result<(), String> {
        if !is_governed_workspace_slug(slug) {
            return Err("VCS broker published workspace slug is not governed".to_string());
        }
        let target = self.published.join(slug);
        match std::fs::symlink_metadata(&target) {
            Ok(_) => validate_private_broker_directory(
                &target,
                self.broker_uid,
                self.broker_gid,
                "published workspace teardown",
            )?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "VCS broker published workspace teardown metadata failed: {error}"
                ))
            }
        }
        std::fs::remove_dir_all(&target)
            .map_err(|error| format!("VCS broker published workspace teardown failed: {error}"))?;
        sync_directory(&self.published)
    }

    #[cfg(test)]
    pub fn publish_successor_content_verified(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
    ) -> Result<VcsBrokerPublicationReceipt, String> {
        self.publish_successor_content_inner(workspace, snapshot, VcsBrokerPublicationFault::None)
    }

    #[cfg(test)]
    fn publish_successor_content_with_fault(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        fault: VcsBrokerPublicationFault,
    ) -> Result<VcsBrokerPublicationReceipt, String> {
        let snapshot = verified_git_snapshot_for_test(&"f".repeat(40));
        self.publish_successor_content_inner(workspace, &snapshot, fault)
    }

    #[cfg(test)]
    fn publish_successor_content_inner(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
        fault: VcsBrokerPublicationFault,
    ) -> Result<VcsBrokerPublicationReceipt, String> {
        let prepared = self.prepare_successor_content(workspace, snapshot)?;
        #[cfg(test)]
        if fault == VcsBrokerPublicationFault::BeforeSwap {
            return Err("injected pre-swap crash".to_string());
        }
        self.promote_prepared_successor(workspace, prepared, fault)
    }

    fn prepare_successor_content(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        snapshot: &VcsBrokerVerifiedSnapshot,
    ) -> Result<VcsBrokerPreparedSuccessor, String> {
        validate_broker_publication_snapshot(workspace, snapshot)?;
        if workspace.stage_root.parent() != Some(self.staging.as_path())
            || workspace.repository_root.parent() != Some(self.repositories.as_path())
            || workspace.published_root.parent() != Some(self.published.as_path())
            || workspace.metadata_root.parent() != Some(workspace.stage_root.as_path())
            || workspace.worktree_root.parent() != Some(workspace.stage_root.as_path())
        {
            return Err("VCS broker private workspace does not belong to this vault".to_string());
        }
        validate_private_broker_directory(
            &workspace.worktree_root,
            self.broker_uid,
            self.broker_gid,
            "staging worktree",
        )?;
        validate_private_broker_directory(
            &workspace.published_root,
            self.broker_uid,
            self.broker_gid,
            "published workspace",
        )?;
        let prepared = self
            .published
            .join(format!(".publish-{}", workspace.request_id));
        let retired = self
            .published
            .join(format!(".retired-{}", workspace.request_id));
        if std::fs::symlink_metadata(&prepared).is_ok()
            || std::fs::symlink_metadata(&retired).is_ok()
        {
            return Err("VCS broker successor reconciliation entry already exists".to_string());
        }
        create_private_broker_directory(
            &prepared,
            self.broker_uid,
            self.broker_gid,
            "prepared successor publication",
        )?;
        let mut budget = BrokerContentBudget::default();
        copy_broker_content_tree(
            &workspace.worktree_root,
            &workspace.worktree_root,
            &prepared,
            &mut budget,
        )?;
        sync_directory(&prepared)?;
        let content_digest = digest_broker_content_root(&prepared)?;
        let predecessor = std::fs::symlink_metadata(&workspace.published_root)
            .map_err(|error| format!("VCS broker predecessor identity failed: {error}"))?;
        let successor = std::fs::symlink_metadata(&prepared)
            .map_err(|error| format!("VCS broker successor identity failed: {error}"))?;
        let intent = VcsBrokerPublicationIntent {
            version: 1,
            request_id: workspace.request_id,
            predecessor_device: predecessor.dev(),
            predecessor_inode: predecessor.ino(),
            successor_device: successor.dev(),
            successor_inode: successor.ino(),
            content_digest: content_digest.clone(),
            backend: snapshot.backend,
            vcs_commit_id: snapshot.commit_id.clone(),
            vcs_change_id: snapshot.change_id.clone(),
        };
        write_broker_publication_intent(workspace, &intent)?;
        let publication_directory = open_broker_directory(&self.published, "publication parent")?;
        let published_name = direct_child_c_string(
            &workspace.published_root,
            &self.published,
            "published workspace",
        )?;
        let prepared_name =
            direct_child_c_string(&prepared, &self.published, "prepared successor")?;
        let retired_name = direct_child_c_string(&retired, &self.published, "retired predecessor")?;
        Ok(VcsBrokerPreparedSuccessor {
            publication_directory,
            prepared_root: prepared,
            retired_root: retired,
            published_name,
            prepared_name,
            retired_name,
            predecessor_device: predecessor.dev(),
            predecessor_inode: predecessor.ino(),
            successor_device: successor.dev(),
            successor_inode: successor.ino(),
            content_digest,
            snapshot: snapshot.clone(),
        })
    }

    fn promote_prepared_successor(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
        prepared: VcsBrokerPreparedSuccessor,
        fault: VcsBrokerPublicationFault,
    ) -> Result<VcsBrokerPublicationReceipt, String> {
        #[cfg(not(test))]
        let _ = fault;
        let VcsBrokerPreparedSuccessor {
            publication_directory,
            prepared_root,
            retired_root,
            published_name,
            prepared_name,
            retired_name,
            predecessor_device,
            predecessor_inode,
            successor_device,
            successor_inode,
            content_digest,
            snapshot,
        } = prepared;
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker publication parent recheck failed: {error}"))?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker publication parent descriptor failed: {error}"))?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            return Err("VCS broker publication parent identity changed before swap".to_string());
        }
        let predecessor = std::fs::symlink_metadata(&workspace.published_root)
            .map_err(|error| format!("VCS broker predecessor recheck failed: {error}"))?;
        let successor = std::fs::symlink_metadata(&prepared_root)
            .map_err(|error| format!("VCS broker successor recheck failed: {error}"))?;
        if predecessor.dev() != predecessor_device
            || predecessor.ino() != predecessor_inode
            || successor.dev() != successor_device
            || successor.ino() != successor_inode
        {
            return Err("VCS broker publication identity changed before swap".to_string());
        }
        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                publication_directory.as_raw_fd(),
                published_name.as_ptr(),
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                libc::RENAME_SWAP,
            )
        } != 0
        {
            return Err(format!(
                "VCS broker successor atomic swap failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err("VCS broker successor publication requires macOS RENAME_SWAP".to_string());
        #[cfg(test)]
        if fault == VcsBrokerPublicationFault::AfterSwap {
            sync_directory(&self.published)?;
            return Err("injected post-swap crash".to_string());
        }
        let visible_successor = std::fs::symlink_metadata(&workspace.published_root)
            .map_err(|error| format!("VCS broker published successor identity failed: {error}"))?;
        let visible_predecessor = std::fs::symlink_metadata(&prepared_root)
            .map_err(|error| format!("VCS broker swapped predecessor identity failed: {error}"))?;
        if visible_successor.dev() != successor_device
            || visible_successor.ino() != successor_inode
            || visible_predecessor.dev() != predecessor_device
            || visible_predecessor.ino() != predecessor_inode
        {
            return Err(
                "VCS broker successor swap identity is ambiguous; reconciliation required"
                    .to_string(),
            );
        }
        if unsafe {
            libc::renameat(
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                publication_directory.as_raw_fd(),
                retired_name.as_ptr(),
            )
        } != 0
        {
            return Err(format!(
                "VCS broker successor was published but predecessor retention requires reconciliation at {}: {}",
                prepared_root.display(),
                std::io::Error::last_os_error()
            ));
        }
        sync_directory(&self.published)?;
        let retained = std::fs::symlink_metadata(&retired_root)
            .map_err(|error| format!("VCS broker retained predecessor identity failed: {error}"))?;
        if retained.dev() != predecessor_device || retained.ino() != predecessor_inode {
            return Err(
                "VCS broker retained predecessor identity is ambiguous; reconciliation required"
                    .to_string(),
            );
        }
        Ok(VcsBrokerPublicationReceipt {
            published_root: workspace.published_root.clone(),
            retired_root,
            published_inode: visible_successor.ino(),
            retired_inode: retained.ino(),
            content_digest,
            vcs_commit_id: snapshot.commit_id,
            vcs_change_id: snapshot.change_id,
        })
    }

    pub fn reconcile_successor_publication(
        &self,
        workspace: &VcsBrokerPrivateWorkspace,
    ) -> Result<VcsBrokerPublicationReceipt, String> {
        if workspace.published_root.parent() != Some(self.published.as_path())
            || workspace.metadata_root.parent() != Some(workspace.stage_root.as_path())
        {
            return Err("VCS broker private workspace does not belong to this vault".to_string());
        }
        let intent = read_broker_publication_intent(workspace)?;
        if intent.version != 1 || intent.request_id != workspace.request_id {
            return Err("VCS broker publication intent identity does not match".to_string());
        }
        let prepared = self
            .published
            .join(format!(".publish-{}", workspace.request_id));
        let retired = self
            .published
            .join(format!(".retired-{}", workspace.request_id));
        let publication_directory = open_broker_directory(&self.published, "publication parent")?;
        let published_name = direct_child_c_string(
            &workspace.published_root,
            &self.published,
            "published workspace",
        )?;
        let prepared_name =
            direct_child_c_string(&prepared, &self.published, "prepared successor")?;
        let retired_name = direct_child_c_string(&retired, &self.published, "retired predecessor")?;
        let published = std::fs::symlink_metadata(&workspace.published_root).map_err(|error| {
            format!("VCS broker published reconciliation identity failed: {error}")
        })?;
        let published_is_successor =
            published.dev() == intent.successor_device && published.ino() == intent.successor_inode;
        let published_is_predecessor = published.dev() == intent.predecessor_device
            && published.ino() == intent.predecessor_inode;
        let prepared_identity = std::fs::symlink_metadata(&prepared).ok();
        let retired_identity = std::fs::symlink_metadata(&retired).ok();
        let prepared_is_successor = prepared_identity.as_ref().is_some_and(|metadata| {
            metadata.dev() == intent.successor_device && metadata.ino() == intent.successor_inode
        });
        let prepared_is_predecessor = prepared_identity.as_ref().is_some_and(|metadata| {
            metadata.dev() == intent.predecessor_device
                && metadata.ino() == intent.predecessor_inode
        });
        let retired_is_predecessor = retired_identity.as_ref().is_some_and(|metadata| {
            metadata.dev() == intent.predecessor_device
                && metadata.ino() == intent.predecessor_inode
        });
        if published_is_predecessor && prepared_is_successor {
            #[cfg(target_os = "macos")]
            if unsafe {
                libc::renameatx_np(
                    publication_directory.as_raw_fd(),
                    published_name.as_ptr(),
                    publication_directory.as_raw_fd(),
                    prepared_name.as_ptr(),
                    libc::RENAME_SWAP,
                )
            } != 0
            {
                return Err(format!(
                    "VCS broker publication reconciliation swap failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            #[cfg(not(target_os = "macos"))]
            return Err(
                "VCS broker successor reconciliation requires macOS RENAME_SWAP".to_string(),
            );
        } else if !published_is_successor {
            return Err(
                "VCS broker publication reconciliation identities are ambiguous".to_string(),
            );
        }
        if retired_is_predecessor {
            return Ok(VcsBrokerPublicationReceipt {
                published_root: workspace.published_root.clone(),
                retired_root: retired,
                published_inode: intent.successor_inode,
                retired_inode: intent.predecessor_inode,
                content_digest: intent.content_digest,
                vcs_commit_id: intent.vcs_commit_id,
                vcs_change_id: intent.vcs_change_id,
            });
        }
        let prepared_after = std::fs::symlink_metadata(&prepared).map_err(|error| {
            format!("VCS broker reconciliation predecessor is unavailable: {error}")
        })?;
        if prepared_after.dev() != intent.predecessor_device
            || prepared_after.ino() != intent.predecessor_inode
            || (!prepared_is_predecessor && !published_is_predecessor)
        {
            return Err("VCS broker reconciliation predecessor identity is ambiguous".to_string());
        }
        if unsafe {
            libc::renameat(
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                publication_directory.as_raw_fd(),
                retired_name.as_ptr(),
            )
        } != 0
        {
            return Err(format!(
                "VCS broker publication predecessor retention failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        sync_directory(&self.published)?;
        Ok(VcsBrokerPublicationReceipt {
            published_root: workspace.published_root.clone(),
            retired_root: retired,
            published_inode: intent.successor_inode,
            retired_inode: intent.predecessor_inode,
            content_digest: intent.content_digest,
            vcs_commit_id: intent.vcs_commit_id,
            vcs_change_id: intent.vcs_change_id,
        })
    }

    pub fn import_repository_snapshot(
        &self,
        source: &VcsBrokerRepositoryHandle,
        workspace: &VcsBrokerPrivateWorkspace,
    ) -> Result<PathBuf, String> {
        if workspace.repository_root.parent() != Some(self.repositories.as_path()) {
            return Err("VCS broker repository slot does not belong to this vault".to_string());
        }
        let prepared = self
            .repositories
            .join(format!(".import-{}", workspace.request_id));
        if std::fs::symlink_metadata(&prepared).is_ok() {
            return Err("VCS broker prepared import already exists".to_string());
        }
        revalidate_repository_handle(source)?;
        create_private_broker_directory(
            &prepared,
            self.broker_uid,
            self.broker_gid,
            "prepared repository import",
        )?;
        let import_result = (|| {
            let mut budget = BrokerContentBudget::default();
            copy_pinned_repository_tree(
                source.directory.as_raw_fd(),
                &prepared,
                Path::new(""),
                &mut budget,
            )?;
            revalidate_repository_handle(source)?;
            sync_directory(&prepared)?;
            let prepared_digest = digest_broker_content_root(&prepared)?;
            if prepared_digest != source.source_content_digest {
                return Err(format!(
                    "VCS broker repository source does not match its registered immutable digest (expected {}, observed {prepared_digest})",
                    source.source_content_digest
                ));
            }
            if std::fs::symlink_metadata(&workspace.repository_root).is_ok() {
                validate_private_broker_directory(
                    &workspace.repository_root,
                    self.broker_uid,
                    self.broker_gid,
                    "reused imported repository",
                )?;
                let repository_digest = digest_broker_content_root(&workspace.repository_root)?;
                if repository_digest != source.source_content_digest {
                    return Err(
                        format!("VCS broker repository generation content drifted; a new generation is required (expected {}, observed {repository_digest})", source.source_content_digest),
                    );
                }
                std::fs::remove_dir_all(&prepared).map_err(|error| {
                    format!("VCS broker duplicate import cleanup failed: {error}")
                })?;
                return Ok(());
            }
            // fd-relative rename via the repositories/ dirfd prevents TOCTOU
            // races where the path could be swapped between validation and rename.
            let repositories_dir = std::fs::File::open(&self.repositories)
                .map_err(|error| format!("VCS broker repositories dirfd open failed: {error}"))?;
            let prepared_name =
                std::ffi::CString::new(prepared.file_name().unwrap().as_encoded_bytes().to_owned())
                    .map_err(|error| {
                        format!("VCS broker prepared import name is not valid: {error}")
                    })?;
            let target_name = std::ffi::CString::new(
                workspace
                    .repository_root
                    .file_name()
                    .unwrap()
                    .as_encoded_bytes()
                    .to_owned(),
            )
            .map_err(|error| format!("VCS broker target name is not valid: {error}"))?;
            if unsafe {
                libc::renameat(
                    repositories_dir.as_raw_fd(),
                    prepared_name.as_ptr(),
                    repositories_dir.as_raw_fd(),
                    target_name.as_ptr(),
                )
            } != 0
            {
                return Err(format!(
                    "VCS broker repository import failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        })();
        if let Err(error) = import_result {
            if std::fs::symlink_metadata(&prepared).is_ok() {
                std::fs::remove_dir_all(&prepared).map_err(|cleanup_error| {
                    format!("{error}; prepared import cleanup failed: {cleanup_error}")
                })?;
            }
            return Err(error);
        }
        sync_directory(&self.repositories)?;
        validate_private_broker_directory(
            &workspace.repository_root,
            self.broker_uid,
            self.broker_gid,
            "imported repository",
        )?;
        Ok(workspace.repository_root.clone())
    }

    pub fn pin_executable(
        &self,
        kind: VcsBrokerExecutableKind,
        source: &Path,
        expected_digest: &str,
    ) -> Result<VcsBrokerPinnedExecutable, String> {
        if expected_digest.len() != 64
            || !expected_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("VCS broker executable digest must be lowercase SHA-256".to_string());
        }
        if !source.is_absolute() {
            return Err("VCS broker executable source path must be absolute".to_string());
        }
        let before = std::fs::symlink_metadata(source)
            .map_err(|error| format!("VCS broker executable source is unavailable: {error}"))?;
        if !before.is_file() || before.file_type().is_symlink() || before.mode() & 0o111 == 0 {
            return Err(
                "VCS broker executable source must be a non-symlink regular file with execute permission"
                    .to_string(),
            );
        }
        let canonical = source.canonicalize().map_err(|error| {
            format!("VCS broker executable source cannot be canonicalized: {error}")
        })?;
        let mut input = std::fs::File::open(&canonical)
            .map_err(|error| format!("VCS broker executable source cannot be opened: {error}"))?;
        let pinned_source = input
            .metadata()
            .map_err(|error| format!("VCS broker executable source identity failed: {error}"))?;
        if pinned_source.dev() != before.dev() || pinned_source.ino() != before.ino() {
            return Err("VCS broker executable source changed before it was opened".to_string());
        }
        let name = match kind {
            VcsBrokerExecutableKind::Git => "git",
            VcsBrokerExecutableKind::Jujutsu => "jj",
        };
        let prepared = self.executables.join(format!(".pin-{name}"));
        let target = self.executables.join(name);
        if std::fs::symlink_metadata(&prepared).is_ok()
            || std::fs::symlink_metadata(&target).is_ok()
        {
            return Err("VCS broker executable slot already exists".to_string());
        }
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&prepared)
            .map_err(|error| format!("VCS broker executable staging failed: {error}"))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = input
                .read(&mut buffer)
                .map_err(|error| format!("VCS broker executable read failed: {error}"))?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            output
                .write_all(&buffer[..count])
                .map_err(|error| format!("VCS broker executable write failed: {error}"))?;
        }
        let actual_digest = format!("{:x}", hasher.finalize());
        if actual_digest != expected_digest {
            drop(output);
            let _ = std::fs::remove_file(&prepared);
            return Err(
                "VCS broker executable digest does not match operator approval".to_string(),
            );
        }
        let after_source = input
            .metadata()
            .map_err(|error| format!("VCS broker executable source recheck failed: {error}"))?;
        if after_source.dev() != pinned_source.dev() || after_source.ino() != pinned_source.ino() {
            return Err("VCS broker executable source changed during copy".to_string());
        }
        output
            .set_permissions(std::fs::Permissions::from_mode(0o700))
            .and_then(|_| output.sync_all())
            .map_err(|error| format!("VCS broker executable finalization failed: {error}"))?;
        drop(output);
        std::fs::rename(&prepared, &target)
            .map_err(|error| format!("VCS broker executable promotion failed: {error}"))?;
        sync_directory(&self.executables)?;
        let file = std::fs::File::open(&target)
            .map_err(|error| format!("VCS broker pinned executable cannot be opened: {error}"))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("VCS broker pinned executable identity failed: {error}"))?;
        let pinned = VcsBrokerPinnedExecutable {
            kind,
            path: target,
            file,
            device: metadata.dev(),
            inode: metadata.ino(),
            digest: actual_digest,
            broker_uid: self.broker_uid,
            broker_gid: self.broker_gid,
        };
        pinned.verify()?;
        Ok(pinned)
    }

    pub fn open_or_pin_executable(
        &self,
        kind: VcsBrokerExecutableKind,
        source: &Path,
        expected_digest: &str,
    ) -> Result<VcsBrokerPinnedExecutable, String> {
        if expected_digest.len() != 64
            || !expected_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("VCS broker executable digest must be lowercase SHA-256".to_string());
        }
        let name = match kind {
            VcsBrokerExecutableKind::Git => "git",
            VcsBrokerExecutableKind::Jujutsu => "jj",
        };
        let prepared = self.executables.join(format!(".pin-{name}"));
        let target = self.executables.join(name);
        let before = match std::fs::symlink_metadata(&target) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return self.pin_executable(kind, source, expected_digest);
            }
            Err(error) => {
                return Err(format!(
                    "VCS broker executable slot cannot be inspected: {error}"
                ));
            }
        };
        if std::fs::symlink_metadata(&prepared).is_ok() {
            return Err("VCS broker executable restart found an ambiguous staged slot".to_string());
        }
        if !before.is_file()
            || before.file_type().is_symlink()
            || before.uid() != self.broker_uid
            || before.gid() != self.broker_gid
            || before.mode() & 0o7777 != 0o700
        {
            return Err("VCS broker existing executable slot identity is invalid".to_string());
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&target)
            .map_err(|error| {
                format!("VCS broker existing executable slot cannot be opened: {error}")
            })?;
        let opened = file.metadata().map_err(|error| {
            format!("VCS broker existing executable slot identity failed: {error}")
        })?;
        if opened.dev() != before.dev()
            || opened.ino() != before.ino()
            || opened.uid() != self.broker_uid
            || opened.gid() != self.broker_gid
            || opened.mode() & 0o7777 != 0o700
        {
            return Err("VCS broker existing executable slot changed before open".to_string());
        }
        let actual_digest = digest_open_file(&file)?;
        if actual_digest != expected_digest {
            return Err("VCS broker existing executable is not operator-approved".to_string());
        }
        let after = std::fs::symlink_metadata(&target).map_err(|error| {
            format!("VCS broker existing executable slot recheck failed: {error}")
        })?;
        if after.dev() != opened.dev()
            || after.ino() != opened.ino()
            || after.uid() != opened.uid()
            || after.gid() != opened.gid()
            || after.mode() & 0o7777 != opened.mode() & 0o7777
        {
            return Err("VCS broker existing executable slot changed during open".to_string());
        }
        let pinned = VcsBrokerPinnedExecutable {
            kind,
            path: target,
            file,
            device: opened.dev(),
            inode: opened.ino(),
            digest: actual_digest,
            broker_uid: self.broker_uid,
            broker_gid: self.broker_gid,
        };
        pinned.verify()?;
        Ok(pinned)
    }
}

fn validate_broker_publication_snapshot(
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
) -> Result<(), String> {
    if snapshot.backend != workspace.backend {
        return Err("VCS broker publication snapshot backend does not match workspace".to_string());
    }
    validate_broker_snapshot_identity(
        snapshot.backend,
        &snapshot.commit_id,
        snapshot.change_id.as_deref(),
    )
}

fn validate_broker_snapshot_identity(
    backend: VcsBackendKind,
    commit_id: &str,
    change_id: Option<&str>,
) -> Result<(), String> {
    if !matches!(commit_id.len(), 40 | 64)
        || !commit_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        || (backend == VcsBackendKind::Git && change_id.is_some())
        || (backend == VcsBackendKind::Jujutsu
            && change_id.is_none_or(|change_id| change_id.is_empty() || change_id.len() > 128))
    {
        return Err("VCS broker publication snapshot identity is invalid".to_string());
    }
    Ok(())
}

fn write_broker_publication_intent(
    workspace: &VcsBrokerPrivateWorkspace,
    intent: &VcsBrokerPublicationIntent,
) -> Result<(), String> {
    let path = workspace.metadata_root.join("publication-intent.json");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("VCS broker publication intent creation failed: {error}"))?;
    serde_json::to_writer(&mut file, intent)
        .map_err(|error| format!("VCS broker publication intent serialization failed: {error}"))?;
    file.write_all(b"\n")
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("VCS broker publication intent durability failed: {error}"))?;
    sync_directory(&workspace.metadata_root)
}

fn read_broker_publication_intent(
    workspace: &VcsBrokerPrivateWorkspace,
) -> Result<VcsBrokerPublicationIntent, String> {
    let path = workspace.metadata_root.join("publication-intent.json");
    let visible = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("VCS broker publication intent is unavailable: {error}"))?;
    let parent = std::fs::symlink_metadata(&workspace.metadata_root)
        .map_err(|error| format!("VCS broker publication metadata identity failed: {error}"))?;
    if !visible.is_file()
        || visible.file_type().is_symlink()
        || visible.mode() & 0o7777 != 0o600
        || visible.uid() != parent.uid()
        || visible.gid() != parent.gid()
    {
        return Err("VCS broker publication intent identity is invalid".to_string());
    }
    let file = std::fs::File::open(&path)
        .map_err(|error| format!("VCS broker publication intent cannot be opened: {error}"))?;
    let retained = file
        .metadata()
        .map_err(|error| format!("VCS broker publication intent descriptor failed: {error}"))?;
    if retained.dev() != visible.dev() || retained.ino() != visible.ino() {
        return Err("VCS broker publication intent changed before open".to_string());
    }
    serde_json::from_reader(file)
        .map_err(|error| format!("VCS broker publication intent is invalid: {error}"))
}

pub(crate) fn digest_broker_content_root(root: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm-vcs-broker-content-v1\0");
    digest_broker_content_directory(root, Path::new(""), &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn verify_broker_publication_artifact(
    root: &Path,
    expected_device: u64,
    expected_inode: u64,
    expected_digest: &str,
) -> Result<(), String> {
    if !root.is_absolute()
        || expected_inode == 0
        || expected_digest.len() != 64
        || !expected_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("VCS broker publication proof input is invalid".to_string());
    }
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| format!("VCS broker publication proof is unavailable: {error}"))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.mode() & 0o7777 != 0o700
        || metadata.dev() != expected_device
        || metadata.ino() != expected_inode
        || digest_broker_content_root(root)? != expected_digest
    {
        return Err("VCS broker publication proof does not match the artifact".to_string());
    }
    Ok(())
}

fn digest_broker_content_directory(
    root: &Path,
    relative: &Path,
    hasher: &mut Sha256,
) -> Result<(), String> {
    let directory = root.join(relative);
    let mut names = std::fs::read_dir(&directory)
        .map_err(|error| format!("VCS broker content digest enumeration failed: {error}"))?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| format!("VCS broker content digest entry failed: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    for name in names {
        let child_relative = relative.join(&name);
        let child = root.join(&child_relative);
        let metadata = std::fs::symlink_metadata(&child)
            .map_err(|error| format!("VCS broker content digest identity failed: {error}"))?;
        let path_bytes = child_relative.as_os_str().as_bytes();
        let path_length = u64::try_from(path_bytes.len())
            .map_err(|_| "VCS broker content digest path is too long".to_string())?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            hasher.update(b"d");
            hasher.update(path_length.to_be_bytes());
            hasher.update(path_bytes);
            digest_broker_content_directory(root, &child_relative, hasher)?;
        } else if metadata.is_file() && !metadata.file_type().is_symlink() {
            hasher.update(b"f");
            hasher.update(path_length.to_be_bytes());
            hasher.update(path_bytes);
            hasher.update([u8::from(metadata.mode() & 0o111 != 0)]);
            hasher.update(metadata.len().to_be_bytes());
            let mut file = std::fs::File::open(&child)
                .map_err(|error| format!("VCS broker content digest file failed: {error}"))?;
            let retained = file
                .metadata()
                .map_err(|error| format!("VCS broker content digest descriptor failed: {error}"))?;
            if retained.dev() != metadata.dev() || retained.ino() != metadata.ino() {
                return Err("VCS broker content changed during digest".to_string());
            }
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = file
                    .read(&mut buffer)
                    .map_err(|error| format!("VCS broker content digest read failed: {error}"))?;
                if count == 0 {
                    break;
                }
                hasher.update(&buffer[..count]);
            }
            let after = file
                .metadata()
                .map_err(|error| format!("VCS broker content digest recheck failed: {error}"))?;
            if after.dev() != metadata.dev()
                || after.ino() != metadata.ino()
                || after.len() != metadata.len()
            {
                return Err("VCS broker content changed during digest".to_string());
            }
        } else if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&child)
                .map_err(|error| format!("VCS broker content digest symlink failed: {error}"))?;
            let target_bytes = target.as_os_str().as_bytes();
            let target_length = u64::try_from(target_bytes.len())
                .map_err(|_| "VCS broker content digest symlink is too long".to_string())?;
            hasher.update(b"l");
            hasher.update(path_length.to_be_bytes());
            hasher.update(path_bytes);
            hasher.update(target_length.to_be_bytes());
            hasher.update(target_bytes);
        } else {
            return Err("VCS broker content digest rejects special files".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
fn verified_git_snapshot_for_test(commit_id: &str) -> VcsBrokerVerifiedSnapshot {
    VcsBrokerVerifiedSnapshot {
        backend: VcsBackendKind::Git,
        commit_id: commit_id.to_string(),
        change_id: None,
    }
}

fn open_broker_directory(path: &Path, label: &str) -> Result<std::fs::File, String> {
    let encoded = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("VCS broker {label} path contains NUL"))?;
    let descriptor = unsafe {
        libc::open(
            encoded.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(format!(
            "VCS broker {label} cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
    let retained = directory
        .metadata()
        .map_err(|error| format!("VCS broker {label} descriptor failed: {error}"))?;
    let visible = std::fs::symlink_metadata(path)
        .map_err(|error| format!("VCS broker {label} identity failed: {error}"))?;
    if !retained.is_dir()
        || visible.file_type().is_symlink()
        || retained.dev() != visible.dev()
        || retained.ino() != visible.ino()
    {
        return Err(format!("VCS broker {label} identity changed"));
    }
    Ok(directory)
}

fn direct_child_c_string(
    path: &Path,
    parent: &Path,
    label: &str,
) -> Result<std::ffi::CString, String> {
    if path.parent() != Some(parent) {
        return Err(format!("VCS broker {label} is not a direct child"));
    }
    let name = path
        .file_name()
        .ok_or_else(|| format!("VCS broker {label} name is unavailable"))?;
    std::ffi::CString::new(name.as_bytes())
        .map_err(|_| format!("VCS broker {label} name contains NUL"))
}

fn digest_open_file(file: &std::fs::File) -> Result<String, String> {
    let mut clone = file
        .try_clone()
        .map_err(|error| format!("VCS broker executable descriptor clone failed: {error}"))?;
    clone
        .seek(std::io::SeekFrom::Start(0))
        .map_err(|error| format!("VCS broker executable rewind failed: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = clone
            .read(&mut buffer)
            .map_err(|error| format!("VCS broker executable verification read failed: {error}"))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub async fn initialize_pinned_git_workspace(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
) -> Result<VcsBrokerGitWorkspace, String> {
    if executable.kind != VcsBrokerExecutableKind::Git {
        return Err("VCS broker Git operation requires the pinned Git executable".to_string());
    }
    executable.verify()?;
    let git_dir = workspace.repository_root.join(".git");
    let git_metadata = std::fs::symlink_metadata(&git_dir)
        .map_err(|error| format!("VCS broker imported Git metadata is unavailable: {error}"))?;
    if !git_metadata.is_dir() || git_metadata.file_type().is_symlink() {
        return Err("VCS broker imported Git metadata must be a non-symlink directory".to_string());
    }
    if workspace.worktree_root.join(".git").exists() {
        return Err("VCS broker worktree must not expose Git metadata".to_string());
    }
    let command_temp = workspace.metadata_root.join("tmp");
    create_private_broker_directory(
        &command_temp,
        executable.broker_uid,
        executable.broker_gid,
        "Git command temp",
    )?;
    let index_file = workspace.metadata_root.join("git-index");
    let head_id = run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &["rev-parse", "--verify", "HEAD^{commit}"],
    )
    .await?
    .trim()
    .to_string();
    if !matches!(head_id.len(), 40 | 64) || !head_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("VCS broker Git HEAD is invalid".to_string());
    }
    run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &["read-tree", "HEAD"],
    )
    .await?;
    let index_metadata = std::fs::symlink_metadata(&index_file)
        .map_err(|error| format!("VCS broker Git index is unavailable: {error}"))?;
    if !index_metadata.is_file() || index_metadata.file_type().is_symlink() {
        return Err("VCS broker Git index must be a non-symlink regular file".to_string());
    }
    std::fs::set_permissions(&index_file, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("VCS broker Git index mode failed: {error}"))?;
    run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &["checkout-index", "--all", "--force"],
    )
    .await?;
    if workspace.worktree_root.join(".git").exists() {
        return Err("VCS broker Git command exposed metadata in the worktree".to_string());
    }
    executable.verify()?;
    Ok(VcsBrokerGitWorkspace {
        git_dir,
        index_file,
        head_id,
    })
}

pub async fn initialize_pinned_jj_workspace(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
) -> Result<VcsBrokerJujutsuWorkspace, String> {
    if executable.kind != VcsBrokerExecutableKind::Jujutsu {
        return Err("VCS broker Jujutsu operation requires the pinned jj executable".to_string());
    }
    executable.verify()?;
    let imported_git_dir = workspace.repository_root.join(".git");
    let git_metadata = std::fs::symlink_metadata(&imported_git_dir)
        .map_err(|error| format!("VCS broker imported Git metadata is unavailable: {error}"))?;
    if !git_metadata.is_dir() || git_metadata.file_type().is_symlink() {
        return Err("VCS broker imported Git metadata must be a non-symlink directory".to_string());
    }
    for metadata_name in [".git", ".jj"] {
        if workspace.worktree_root.join(metadata_name).exists() {
            return Err(format!(
                "VCS broker Jujutsu worktree must not expose {metadata_name} metadata"
            ));
        }
    }
    let command_temp = workspace.metadata_root.join("tmp");
    create_private_broker_directory(
        &command_temp,
        executable.broker_uid,
        executable.broker_gid,
        "Jujutsu command temp",
    )?;
    let git_snapshot_root = workspace.metadata_root.join("jj-git-snapshot");
    create_private_broker_directory(
        &git_snapshot_root,
        executable.broker_uid,
        executable.broker_gid,
        "Jujutsu Git staging snapshot",
    )?;
    let imported = open_broker_directory(&workspace.repository_root, "imported repository")?;
    let mut budget = BrokerContentBudget::default();
    copy_pinned_repository_tree(
        imported.as_raw_fd(),
        &git_snapshot_root,
        Path::new(""),
        &mut budget,
    )?;
    sync_directory(&git_snapshot_root)?;
    let git_dir = git_snapshot_root.join(".git");
    let staged_git_metadata = std::fs::symlink_metadata(&git_dir)
        .map_err(|error| format!("VCS broker staged Git metadata is unavailable: {error}"))?;
    if !staged_git_metadata.is_dir() || staged_git_metadata.file_type().is_symlink() {
        return Err("VCS broker staged Git metadata must be a non-symlink directory".to_string());
    }
    let repository_root = workspace.metadata_root.join("jj-repository");
    let git_arg = git_dir.to_string_lossy().into_owned();
    let repository_arg = repository_root.to_string_lossy().into_owned();
    run_pinned_jj_command(
        executable,
        workspace,
        &command_temp,
        &git_snapshot_root,
        &[
            "git",
            "init",
            "--no-colocate",
            "--git-repo",
            git_arg.as_str(),
            repository_arg.as_str(),
        ],
    )
    .await?;
    let store_root = repository_root.join(".jj/repo");
    std::fs::set_permissions(&store_root, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("VCS broker Jujutsu repository store mode failed: {error}"))?;
    validate_private_broker_directory(
        &store_root,
        executable.broker_uid,
        executable.broker_gid,
        "Jujutsu repository store",
    )?;
    let worktree_arg = workspace.worktree_root.to_string_lossy().into_owned();
    run_pinned_jj_command(
        executable,
        workspace,
        &command_temp,
        &git_snapshot_root,
        &[
            "-R",
            repository_arg.as_str(),
            "workspace",
            "add",
            "--name",
            "broker",
            "--sparse-patterns",
            "full",
            worktree_arg.as_str(),
        ],
    )
    .await?;
    let identity = run_pinned_jj_command(
        executable,
        workspace,
        &command_temp,
        &git_snapshot_root,
        &[
            "-R",
            worktree_arg.as_str(),
            "log",
            "--no-graph",
            "-r",
            "@-",
            "-T",
            "commit_id ++ \"\\n\" ++ change_id ++ \"\\n\"",
        ],
    )
    .await?;
    let mut lines = identity.lines();
    let commit_id = lines.next().unwrap_or_default().to_string();
    let change_id = lines.next().unwrap_or_default().to_string();
    if commit_id.is_empty()
        || change_id.is_empty()
        || lines.any(|line| !line.is_empty())
        || !commit_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("VCS broker Jujutsu identity output is invalid or ambiguous".to_string());
    }
    let worktree_control = workspace.worktree_root.join(".jj");
    let control_metadata = std::fs::symlink_metadata(&worktree_control).map_err(|error| {
        format!("VCS broker Jujutsu working-copy control is unavailable: {error}")
    })?;
    if !control_metadata.is_dir() || control_metadata.file_type().is_symlink() {
        return Err(
            "VCS broker Jujutsu working-copy control must be a non-symlink directory".to_string(),
        );
    }
    std::fs::remove_dir_all(&worktree_control)
        .map_err(|error| format!("VCS broker Jujutsu control removal failed: {error}"))?;
    sync_directory(&workspace.worktree_root)?;
    if workspace.worktree_root.join(".git").exists() || worktree_control.exists() {
        return Err("VCS broker Jujutsu metadata remained exposed in the worktree".to_string());
    }
    executable.verify()?;
    Ok(VcsBrokerJujutsuWorkspace {
        store_root,
        commit_id,
        change_id,
    })
}

async fn run_pinned_jj_command(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
    command_temp: &Path,
    git_snapshot_root: &Path,
    arguments: &[&str],
) -> Result<String, String> {
    executable.verify()?;
    #[cfg(target_os = "macos")]
    let mut command = {
        let repository_root = git_snapshot_root.canonicalize().map_err(|error| {
            format!("VCS broker Git staging snapshot cannot be resolved: {error}")
        })?;
        let metadata_root = workspace
            .metadata_root
            .canonicalize()
            .map_err(|error| format!("VCS broker metadata cannot be resolved: {error}"))?;
        let worktree_root = workspace
            .worktree_root
            .canonicalize()
            .map_err(|error| format!("VCS broker worktree cannot be resolved: {error}"))?;
        let executable_path = executable
            .path
            .canonicalize()
            .map_err(|error| format!("VCS broker executable cannot be resolved: {error}"))?;
        let mut ancestors = std::collections::BTreeSet::new();
        for path in [
            &repository_root,
            &metadata_root,
            &worktree_root,
            &executable_path,
        ] {
            ancestors.extend(path.ancestors().skip(1).map(Path::to_path_buf));
        }
        let traversal = ancestors
            .iter()
            .map(|path| {
                format!(
                    "(allow file-read* (literal \"{}\"))",
                    escape_broker_sandbox_path(path)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow sysctl-read) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library/Developer\") \
               (subpath \"/private/etc\") (subpath \"/private/var/db\") \
               (subpath \"/dev\")) \
             (allow file-read* file-write* (subpath \"{}\") (subpath \"{}\") (subpath \"{}\")) \
             {} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{}\")) \
             (deny network*)",
            escape_broker_sandbox_path(&repository_root),
            escape_broker_sandbox_path(&metadata_root),
            escape_broker_sandbox_path(&worktree_root),
            traversal,
            escape_broker_sandbox_path(&executable_path),
        );
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-p").arg(profile).arg(&executable_path);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        return Err(
            "VCS broker command execution requires the configured macOS native sandbox".to_string(),
        );
        #[allow(unreachable_code)]
        tokio::process::Command::new(&executable.path)
    };
    crate::tools::subprocess_env::apply_sealed_env_tokio(&mut command);
    command
        .env("HOME", command_temp)
        .env("TMPDIR", command_temp)
        .env("TEMP", command_temp)
        .args(["--no-pager", "--color=never", "--config-file", "/dev/null"])
        .args(["--config", "signing.behavior=drop"])
        .args(arguments)
        .current_dir(&workspace.worktree_root);
    let (stdout, stderr, code) = crate::harness::run_owned_command(
        command,
        VCS_BROKER_COMMAND_TIMEOUT,
        VCS_BROKER_COMMAND_OUTPUT_LIMIT,
    )
    .await
    .map_err(|error| format!("VCS broker Jujutsu command failed: {error}"))?;
    executable.verify()?;
    if code != 0 {
        return Err(format!(
            "VCS broker Jujutsu command exited with {code}: {stderr}"
        ));
    }
    Ok(stdout)
}

async fn run_pinned_git_command(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
    git_dir: &Path,
    index_file: &Path,
    command_temp: &Path,
    arguments: &[&str],
) -> Result<String, String> {
    executable.verify()?;
    #[cfg(target_os = "macos")]
    let mut command = {
        let read_root = workspace
            .repository_root
            .canonicalize()
            .map_err(|error| format!("VCS broker repository cannot be resolved: {error}"))?;
        let metadata_root = workspace
            .metadata_root
            .canonicalize()
            .map_err(|error| format!("VCS broker metadata cannot be resolved: {error}"))?;
        let worktree_root = workspace
            .worktree_root
            .canonicalize()
            .map_err(|error| format!("VCS broker worktree cannot be resolved: {error}"))?;
        let executable_path = executable
            .path
            .canonicalize()
            .map_err(|error| format!("VCS broker executable cannot be resolved: {error}"))?;
        let mut ancestors = std::collections::BTreeSet::new();
        for path in [&read_root, &metadata_root, &worktree_root, &executable_path] {
            ancestors.extend(path.ancestors().skip(1).map(Path::to_path_buf));
        }
        let traversal = ancestors
            .iter()
            .map(|path| {
                format!(
                    "(allow file-read* (literal \"{}\"))",
                    escape_broker_sandbox_path(path)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow sysctl-read) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library/Developer\") \
               (subpath \"/private/etc\") (subpath \"/private/var/db\") \
               (subpath \"/dev\")) \
             (allow file-read* (subpath \"{}\")) \
             (allow file-read* file-write* (subpath \"{}\") (subpath \"{}\")) \
             {} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{}\")) \
             (deny network*)",
            escape_broker_sandbox_path(&read_root),
            escape_broker_sandbox_path(&metadata_root),
            escape_broker_sandbox_path(&worktree_root),
            traversal,
            escape_broker_sandbox_path(&executable_path),
        );
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-p").arg(profile).arg(&executable_path);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        return Err(
            "VCS broker command execution requires the configured macOS native sandbox".to_string(),
        );
        #[allow(unreachable_code)]
        tokio::process::Command::new(&executable.path)
    };
    crate::tools::subprocess_env::apply_sealed_env_tokio(&mut command);
    command
        .env("HOME", command_temp)
        .env("TMPDIR", command_temp)
        .env("TEMP", command_temp)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_DIR", git_dir)
        .env("GIT_COMMON_DIR", git_dir)
        .env("GIT_WORK_TREE", &workspace.worktree_root)
        .env("GIT_INDEX_FILE", index_file)
        .args(arguments)
        .current_dir(&workspace.worktree_root);
    let (stdout, stderr, code) = crate::harness::run_owned_command(
        command,
        VCS_BROKER_COMMAND_TIMEOUT,
        VCS_BROKER_COMMAND_OUTPUT_LIMIT,
    )
    .await
    .map_err(|error| format!("VCS broker Git command failed: {error}"))?;
    executable.verify()?;
    if code != 0 {
        return Err(format!(
            "VCS broker Git command exited with {code}: {stderr}"
        ));
    }
    Ok(stdout)
}

#[cfg(target_os = "macos")]
fn escape_broker_sandbox_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn revalidate_repository_handle(source: &VcsBrokerRepositoryHandle) -> Result<(), String> {
    let metadata = source
        .directory
        .metadata()
        .map_err(|error| format!("VCS broker pinned repository identity failed: {error}"))?;
    let device = i64::try_from(metadata.dev())
        .map_err(|_| "VCS broker repository device exceeds the database range".to_string())?;
    let inode = i64::try_from(metadata.ino())
        .map_err(|_| "VCS broker repository inode exceeds the database range".to_string())?;
    if !metadata.is_dir() || device != source.root_device || inode != source.root_inode {
        return Err("VCS broker pinned repository identity changed".to_string());
    }
    Ok(())
}

fn copy_pinned_repository_tree(
    directory_fd: RawFd,
    destination: &Path,
    relative: &Path,
    budget: &mut BrokerContentBudget,
) -> Result<(), String> {
    for name in directory_entry_names(directory_fd)? {
        budget.entries = budget
            .entries
            .checked_add(1)
            .ok_or_else(|| "VCS broker repository entry count overflowed".to_string())?;
        if budget.entries > VCS_BROKER_MAX_CONTENT_ENTRIES {
            return Err("VCS broker repository exceeds the entry limit".to_string());
        }
        let encoded = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| "VCS broker repository entry contains NUL".to_string())?;
        let mut observed: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `directory_fd` is a pinned open directory; `encoded` is a
        // NUL-terminated direct child name and `observed` is a valid output.
        let status = unsafe {
            libc::fstatat(
                directory_fd,
                encoded.as_ptr(),
                &mut observed,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if status != 0 {
            return Err(format!(
                "VCS broker repository entry identity failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let destination_path = destination.join(&name);
        let relative_path = relative.join(&name);
        match observed.st_mode & libc::S_IFMT {
            libc::S_IFDIR => {
                let child = openat_file(
                    directory_fd,
                    &encoded,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )?;
                verify_opened_identity(&child, &observed, "directory")?;
                std::fs::create_dir(&destination_path).map_err(|error| {
                    format!("VCS broker repository directory copy failed: {error}")
                })?;
                std::fs::set_permissions(&destination_path, std::fs::Permissions::from_mode(0o700))
                    .map_err(|error| {
                        format!("VCS broker repository directory mode failed: {error}")
                    })?;
                copy_pinned_repository_tree(
                    child.as_raw_fd(),
                    &destination_path,
                    &relative_path,
                    budget,
                )?;
                sync_directory(&destination_path)?;
            }
            libc::S_IFREG => {
                let mut child = openat_file(
                    directory_fd,
                    &encoded,
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )?;
                verify_opened_identity(&child, &observed, "file")?;
                let remaining = VCS_BROKER_MAX_CONTENT_BYTES.saturating_sub(budget.bytes);
                let mut output = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&destination_path)
                    .map_err(|error| {
                        format!("VCS broker repository file destination failed: {error}")
                    })?;
                let copied = std::io::copy(&mut (&mut child).take(remaining + 1), &mut output)
                    .map_err(|error| format!("VCS broker repository file copy failed: {error}"))?;
                if copied > remaining {
                    return Err("VCS broker repository exceeds the byte limit".to_string());
                }
                budget.bytes += copied;
                let mode = if observed.st_mode & 0o111 == 0 {
                    0o600
                } else {
                    0o700
                };
                output
                    .set_permissions(std::fs::Permissions::from_mode(mode))
                    .and_then(|_| output.sync_all())
                    .map_err(|error| {
                        format!("VCS broker repository file finalization failed: {error}")
                    })?;
                verify_opened_identity(&child, &observed, "file")?;
            }
            libc::S_IFLNK => {
                let target = readlinkat_path(directory_fd, &encoded)?;
                validate_relative_import_symlink(&relative_path, &target)?;
                budget.bytes = budget
                    .bytes
                    .checked_add(target.as_os_str().as_encoded_bytes().len() as u64)
                    .ok_or_else(|| "VCS broker repository byte count overflowed".to_string())?;
                if budget.bytes > VCS_BROKER_MAX_CONTENT_BYTES {
                    return Err("VCS broker repository exceeds the byte limit".to_string());
                }
                std::os::unix::fs::symlink(&target, &destination_path).map_err(|error| {
                    format!("VCS broker repository symlink copy failed: {error}")
                })?;
            }
            _ => {
                return Err("VCS broker repository contains an unsupported file type".to_string());
            }
        }
    }
    Ok(())
}

fn openat_file(
    parent: RawFd,
    name: &std::ffi::CStr,
    flags: libc::c_int,
) -> Result<std::fs::File, String> {
    // SAFETY: `parent` is a live directory fd and `name` is a direct,
    // NUL-terminated child name. Ownership of the returned fd transfers once.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(format!(
            "VCS broker repository entry open failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

fn verify_opened_identity(
    opened: &std::fs::File,
    observed: &libc::stat,
    kind: &str,
) -> Result<(), String> {
    let metadata = opened
        .metadata()
        .map_err(|error| format!("VCS broker repository {kind} identity failed: {error}"))?;
    if metadata.dev() != observed.st_dev as u64 || metadata.ino() != observed.st_ino as u64 {
        return Err(format!(
            "VCS broker repository {kind} changed before it was opened"
        ));
    }
    Ok(())
}

fn readlinkat_path(parent: RawFd, name: &std::ffi::CStr) -> Result<PathBuf, String> {
    let mut buffer = vec![0u8; libc::PATH_MAX as usize + 1];
    // SAFETY: the fd/name identify a symlink and the writable buffer is valid.
    let length = unsafe {
        libc::readlinkat(
            parent,
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if length < 0 {
        return Err(format!(
            "VCS broker repository symlink read failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if length as usize == buffer.len() {
        return Err("VCS broker repository symlink target is too long".to_string());
    }
    buffer.truncate(length as usize);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

fn validate_relative_import_symlink(relative_path: &Path, target: &Path) -> Result<(), String> {
    if target.is_absolute() {
        return Err("VCS broker repository symlink escapes its snapshot".to_string());
    }
    let mut resolved = relative_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_os_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for component in target.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(value) => resolved.push(value.to_os_string()),
            std::path::Component::ParentDir => {
                if resolved.pop().is_none() {
                    return Err("VCS broker repository symlink escapes its snapshot".to_string());
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err("VCS broker repository symlink escapes its snapshot".to_string());
            }
        }
    }
    Ok(())
}

struct DirectoryStream(*mut libc::DIR);

impl Drop for DirectoryStream {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { libc::closedir(self.0) };
        }
    }
}

fn directory_entry_names(directory_fd: RawFd) -> Result<Vec<std::ffi::OsString>, String> {
    // Reopen `.` relative to the pinned directory to get an independent file
    // description and directory offset. `dup` would share the retained
    // descriptor's offset and make a second import silently enumerate nothing.
    let dot = b".\0";
    let duplicate = unsafe {
        libc::openat(
            directory_fd,
            dot.as_ptr().cast(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if duplicate < 0 {
        return Err(format!(
            "VCS broker repository directory duplication failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let pointer = unsafe { libc::fdopendir(duplicate) };
    if pointer.is_null() {
        unsafe { libc::close(duplicate) };
        return Err(format!(
            "VCS broker repository directory stream failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let stream = DirectoryStream(pointer);
    let mut names = Vec::new();
    loop {
        set_errno_zero();
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = current_errno();
            if error == 0 {
                break;
            }
            return Err(format!(
                "VCS broker repository directory read failed: {}",
                std::io::Error::from_raw_os_error(error)
            ));
        }
        let bytes = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        names.push(std::ffi::OsString::from_vec(bytes.to_vec()));
    }
    names.sort();
    Ok(names)
}

#[cfg(target_os = "linux")]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

fn set_errno_zero() {
    unsafe { *errno_pointer() = 0 };
}

fn current_errno() -> libc::c_int {
    unsafe { *errno_pointer() }
}

/// Whether `slug` is a governed workspace slug (`workspace-<32 lowercase hex>`,
/// as produced by `WorkspaceIdentity::slug`). Clone provisioning accepts only
/// governed slugs as parent/target, so a clone can never name an arbitrary
/// `published/` child or escape via path separators.
fn is_governed_workspace_slug(slug: &str) -> bool {
    slug.strip_prefix("workspace-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn create_private_broker_directory(
    path: &Path,
    broker_uid: u32,
    broker_gid: u32,
    label: &str,
) -> Result<(), String> {
    std::fs::create_dir(path)
        .map_err(|error| format!("VCS broker {label} cannot be created: {error}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("VCS broker {label} permissions cannot be applied: {error}"))?;
    validate_private_broker_directory(path, broker_uid, broker_gid, label)
}

#[derive(Default)]
struct BrokerContentBudget {
    entries: usize,
    bytes: u64,
}

fn copy_broker_content_tree(
    content_root: &Path,
    source: &Path,
    destination: &Path,
    budget: &mut BrokerContentBudget,
) -> Result<(), String> {
    let mut entries = std::fs::read_dir(source)
        .map_err(|error| format!("VCS broker content cannot be enumerated: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("VCS broker content entry is unavailable: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        budget.entries = budget
            .entries
            .checked_add(1)
            .ok_or_else(|| "VCS broker content entry count overflowed".to_string())?;
        if budget.entries > VCS_BROKER_MAX_CONTENT_ENTRIES {
            return Err("VCS broker content exceeds the entry limit".to_string());
        }
        let name = entry.file_name();
        if name == ".git" || name == ".jj" {
            return Err("VCS broker content contains forbidden VCS metadata".to_string());
        }
        let source_path = entry.path();
        let destination_path = destination.join(&name);
        let metadata = std::fs::symlink_metadata(&source_path)
            .map_err(|error| format!("VCS broker content metadata is unavailable: {error}"))?;
        if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&source_path)
                .map_err(|error| format!("VCS broker content symlink is unreadable: {error}"))?;
            validate_contained_content_symlink(content_root, &source_path, &target)?;
            budget.bytes = budget
                .bytes
                .checked_add(target.as_os_str().as_encoded_bytes().len() as u64)
                .ok_or_else(|| "VCS broker content byte count overflowed".to_string())?;
            if budget.bytes > VCS_BROKER_MAX_CONTENT_BYTES {
                return Err("VCS broker content exceeds the byte limit".to_string());
            }
            std::os::unix::fs::symlink(&target, &destination_path)
                .map_err(|error| format!("VCS broker content symlink copy failed: {error}"))?;
        } else if metadata.is_dir() {
            std::fs::create_dir(&destination_path)
                .map_err(|error| format!("VCS broker content directory copy failed: {error}"))?;
            std::fs::set_permissions(&destination_path, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("VCS broker content directory mode failed: {error}"))?;
            copy_broker_content_tree(content_root, &source_path, &destination_path, budget)?;
            sync_directory(&destination_path)?;
        } else if metadata.is_file() {
            budget.bytes = budget
                .bytes
                .checked_add(metadata.len())
                .ok_or_else(|| "VCS broker content byte count overflowed".to_string())?;
            if budget.bytes > VCS_BROKER_MAX_CONTENT_BYTES {
                return Err("VCS broker content exceeds the byte limit".to_string());
            }
            std::fs::copy(&source_path, &destination_path)
                .map_err(|error| format!("VCS broker content file copy failed: {error}"))?;
            let mode = if metadata.mode() & 0o111 == 0 {
                0o600
            } else {
                0o700
            };
            std::fs::set_permissions(&destination_path, std::fs::Permissions::from_mode(mode))
                .map_err(|error| format!("VCS broker content file mode failed: {error}"))?;
            std::fs::File::open(&destination_path)
                .and_then(|file| file.sync_all())
                .map_err(|error| format!("VCS broker content file sync failed: {error}"))?;
        } else {
            return Err("VCS broker content contains an unsupported file type".to_string());
        }
    }
    Ok(())
}

/// Copy-on-write backend that materialized a workspace clone. The broker records
/// it so a degrade to a slower path — a cross-device destination, a non-CoW
/// filesystem, or a forced fallback — is explicit and receiptable, never silent.
/// This is the y5x "probe-and-degrade, never assume" contract made observable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceCloneBackend {
    /// APFS `clonefile(2)`: a single-syscall, O(metadata) whole-tree clone.
    AppleClonefile,
    /// Linux reflink (`FICLONE`): O(metadata) per file on XFS/BTRFS/ext4. A
    /// later, Linux-verifiable slice; today non-macOS degrades to
    /// [`Self::RecursiveCopy`].
    LinuxReflink,
    /// Universal recursive copy: the always-available fallback when no native
    /// copy-on-write primitive applies, or when one is forced for coverage.
    RecursiveCopy,
}

impl WorkspaceCloneBackend {
    /// Stable machine slug for workspace-ledger rows and governance receipts.
    pub fn slug(self) -> &'static str {
        match self {
            Self::AppleClonefile => "apple_clonefile",
            Self::LinuxReflink => "linux_reflink",
            Self::RecursiveCopy => "recursive_copy",
        }
    }

    /// Whether a native copy-on-write primitive served the clone, as opposed to
    /// the full-byte recursive fallback.
    pub fn is_copy_on_write(self) -> bool {
        matches!(self, Self::AppleClonefile | Self::LinuxReflink)
    }
}

/// Materializes `destination` as an isolated clone of the broker-owned,
/// already-validated `source` content tree, preferring a native copy-on-write
/// primitive and degrading to the validated recursive copy when none applies.
///
/// Fixed probe order ("never assume"):
///   1. APFS `clonefile(2)` on macOS — the whole tree in one syscall.
///   2. Linux reflink — a later slice; today non-macOS falls through to (3).
///   3. Recursive copy — the universal fallback ([`copy_broker_content_tree`]),
///      which re-applies the entry/byte budget and symlink-containment rules.
///
/// A cross-device or non-CoW source makes the native primitive report
/// `ENOTSUP`/`EXDEV`; that degrades to the recursive copy and is surfaced through
/// the returned backend so the caller can receipt it rather than assume a fast
/// clone happened. `force_fallback` takes the recursive path unconditionally,
/// giving deterministic coverage of the degrade path on any filesystem
/// (including APFS, where the native path would otherwise always win).
///
/// `source` MUST be a broker-private, already-validated tree: the native clone
/// reproduces it faithfully without re-walking, so no unvalidated content is
/// introduced. `destination` MUST NOT exist and its parent MUST be broker-owned;
/// the materialized clone is re-checked to be a private broker directory before
/// it is returned.
pub fn clone_broker_content_tree_cow(
    source: &Path,
    destination: &Path,
    broker_uid: u32,
    broker_gid: u32,
    force_fallback: bool,
) -> Result<WorkspaceCloneBackend, String> {
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err("VCS broker workspace clone destination already exists".to_string());
    }
    if !force_fallback {
        if let Some(backend) = try_native_workspace_clone(source, destination)? {
            // Defense in depth: a native clone must land as a private broker
            // directory, exactly like a freshly provisioned workspace. Keep the
            // clone atomic — a rejected clone leaves no partial tree behind.
            if let Err(error) = validate_private_broker_directory(
                destination,
                broker_uid,
                broker_gid,
                "workspace clone",
            ) {
                let _ = std::fs::remove_dir_all(destination);
                return Err(error);
            }
            sync_directory(destination)?;
            return Ok(backend);
        }
    }
    create_private_broker_directory(destination, broker_uid, broker_gid, "workspace clone")?;
    let mut budget = BrokerContentBudget::default();
    if let Err(error) = copy_broker_content_tree(source, source, destination, &mut budget) {
        // Atomic fallback: a rejected copy (forbidden metadata, budget overflow,
        // uncontained symlink) leaves no partial clone for a retry to trip on.
        let _ = std::fs::remove_dir_all(destination);
        return Err(error);
    }
    sync_directory(destination)?;
    Ok(WorkspaceCloneBackend::RecursiveCopy)
}

/// Attempts the platform-native copy-on-write clone. `Ok(None)` is the only
/// non-fatal miss — a non-CoW filesystem or a cross-device source — and means
/// "degrade to the recursive copy"; `Err` is a real failure the caller must not
/// paper over.
#[cfg(target_os = "macos")]
fn try_native_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    let source_c = path_c_string(source, "workspace clone source")?;
    let destination_c = path_c_string(destination, "workspace clone destination")?;
    // flags 0: clone the tree as-is, preserving symlinks as symlinks and the
    // source's broker-private owner and mode.
    let result = unsafe { libc::clonefile(source_c.as_ptr(), destination_c.as_ptr(), 0) };
    if result == 0 {
        return Ok(Some(WorkspaceCloneBackend::AppleClonefile));
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        // Non-CoW filesystem or a cross-device destination: degrade, don't fail.
        // (On macOS EOPNOTSUPP == ENOTSUP, so ENOTSUP covers both.)
        Some(libc::ENOTSUP) | Some(libc::EXDEV) => Ok(None),
        _ => Err(format!("VCS broker workspace clonefile failed: {error}")),
    }
}

#[cfg(not(target_os = "macos"))]
fn try_native_workspace_clone(
    _source: &Path,
    _destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    // Linux reflink (FICLONE) is a later, Linux-verifiable slice. Until then the
    // universal recursive copy is the complete, correct behavior on this host.
    Ok(None)
}

/// A `CString` of a full filesystem path for the raw clone syscalls, rejecting
/// an interior NUL rather than silently truncating.
fn path_c_string(path: &Path, label: &str) -> Result<std::ffi::CString, String> {
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes().to_owned())
        .map_err(|error| format!("VCS broker {label} path is not valid: {error}"))
}

fn validate_contained_content_symlink(
    content_root: &Path,
    source_path: &Path,
    target: &Path,
) -> Result<(), String> {
    if target.is_absolute() {
        return Err("VCS broker content symlink escapes the content root".to_string());
    }
    let parent = source_path
        .parent()
        .and_then(|parent| parent.strip_prefix(content_root).ok())
        .ok_or_else(|| {
            "VCS broker content symlink source is outside the content root".to_string()
        })?;
    let mut resolved = parent
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_os_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for component in target.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(value) => {
                if value == ".git" || value == ".jj" {
                    return Err("VCS broker content symlink targets VCS metadata".to_string());
                }
                resolved.push(value.to_os_string());
            }
            std::path::Component::ParentDir => {
                if resolved.pop().is_none() {
                    return Err("VCS broker content symlink escapes the content root".to_string());
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err("VCS broker content symlink escapes the content root".to_string());
            }
        }
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), String> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("VCS broker directory sync failed: {error}"))
}

fn validate_private_broker_directory(
    path: &Path,
    broker_uid: u32,
    broker_gid: u32,
    label: &str,
) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("VCS broker {label} metadata is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!(
            "VCS broker {label} must be a non-symlink directory"
        ));
    }
    if metadata.uid() != broker_uid || metadata.gid() != broker_gid {
        return Err(format!(
            "VCS broker {label} must be owned by the dedicated broker identity"
        ));
    }
    if metadata.mode() & 0o7777 != 0o700 {
        return Err(format!("VCS broker {label} must have mode 0700"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VcsBrokerPeerPolicy {
    uid: u32,
    gid: u32,
}

impl VcsBrokerPeerPolicy {
    pub fn new(uid: u32, gid: u32) -> Result<Self, String> {
        if uid == u32::MAX || gid == u32::MAX {
            return Err("VCS broker peer policy contains an invalid identity".to_string());
        }
        Ok(Self { uid, gid })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedVcsBrokerPeer {
    uid: u32,
    gid: u32,
    pid: u32,
    pid_version: u32,
}

impl VerifiedVcsBrokerPeer {
    pub fn uid(&self) -> u32 {
        self.uid
    }

    pub fn gid(&self) -> u32 {
        self.gid
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn pid_version(&self) -> u32 {
        self.pid_version
    }
}

pub fn verify_broker_peer(
    stream: &UnixStream,
    policy: &VcsBrokerPeerPolicy,
) -> Result<VerifiedVcsBrokerPeer, String> {
    let peer = unix_peer_identity(stream)?;
    if peer.uid != policy.uid || peer.gid != policy.gid {
        return Err("VCS broker peer identity is not authorized".to_string());
    }
    Ok(peer)
}

pub fn receive_one_shot_broker_stream(control: &UnixStream) -> Result<UnixStream, String> {
    let mut payload = [0_u8; 1];
    let mut io = libc::iovec {
        iov_base: payload.as_mut_ptr().cast(),
        iov_len: payload.len(),
    };
    let control_len = unsafe {
        libc::CMSG_SPACE((2 * std::mem::size_of::<libc::c_int>()) as libc::c_uint) as usize
    };
    let word = std::mem::size_of::<usize>();
    let mut ancillary = vec![0_usize; control_len.div_ceil(word)];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut io;
    message.msg_iovlen = 1;
    message.msg_control = ancillary.as_mut_ptr().cast();
    message.msg_controllen = control_len
        .try_into()
        .map_err(|_| "VCS broker control handoff buffer is too large".to_string())?;
    // Bound the blocking recvmsg: a verified peer that connects but never donates
    // the descriptor must not hold a worker thread and admission slot open. A
    // legitimate supervisor donates immediately, so the timeout only fires on a
    // hung or misbehaving peer, which then fails closed via the `received < 0`
    // branch. SO_RCVTIMEO applies to recvmsg and yields EAGAIN on expiry.
    control
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .map_err(|error| {
            format!("VCS broker control handoff deadline cannot be installed: {error}")
        })?;
    let received = unsafe { libc::recvmsg(control.as_raw_fd(), &mut message, 0) };
    if received < 0 {
        return Err(format!(
            "VCS broker control handoff receive failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut descriptors = Vec::new();
    let mut ancillary_error = None;
    let mut header = unsafe { libc::CMSG_FIRSTHDR(&message) };
    while !header.is_null() {
        let current = unsafe { &*header };
        if current.cmsg_level != libc::SOL_SOCKET || current.cmsg_type != libc::SCM_RIGHTS {
            ancillary_error = Some("VCS broker control handoff contains unknown ancillary data");
        } else {
            let header_len = unsafe { libc::CMSG_LEN(0) as usize };
            let current_len = current.cmsg_len as usize;
            if current_len < header_len {
                ancillary_error = Some("VCS broker control handoff descriptor frame is malformed");
            } else {
                let bytes = current_len - header_len;
                if bytes % std::mem::size_of::<libc::c_int>() != 0 {
                    ancillary_error =
                        Some("VCS broker control handoff descriptor frame is malformed");
                }
                let count = bytes / std::mem::size_of::<libc::c_int>();
                let data = unsafe { libc::CMSG_DATA(header).cast::<libc::c_int>() };
                for index in 0..count {
                    descriptors.push(unsafe { *data.add(index) });
                }
            }
        }
        header = unsafe { libc::CMSG_NXTHDR(&message, header) };
    }
    if let Some(error) = ancillary_error {
        close_raw_descriptors(&descriptors);
        return Err(error.to_string());
    }
    if received != 1 || payload[0] != 1 {
        close_raw_descriptors(&descriptors);
        return Err(
            "VCS broker direct request protocol is forbidden; a one-shot control handoff is required"
                .to_string(),
        );
    }
    if message.msg_flags & libc::MSG_CTRUNC != 0 {
        close_raw_descriptors(&descriptors);
        return Err("VCS broker control handoff ancillary data was truncated".to_string());
    }
    if descriptors.len() != 1 {
        close_raw_descriptors(&descriptors);
        return Err("VCS broker control handoff must donate exactly one descriptor".to_string());
    }
    let descriptor = descriptors[0];
    let mut socket_type: libc::c_int = 0;
    let mut socket_type_len = std::mem::size_of_val(&socket_type) as libc::socklen_t;
    let socket_result = unsafe {
        libc::getsockopt(
            descriptor,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut socket_type as *mut libc::c_int).cast(),
            &mut socket_type_len,
        )
    };
    if socket_result != 0
        || socket_type_len as usize != std::mem::size_of_val(&socket_type)
        || socket_type != libc::SOCK_STREAM
    {
        close_raw_descriptors(&descriptors);
        return Err("VCS broker control handoff descriptor is not a stream socket".to_string());
    }
    let mut peer_address: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut peer_address_len = std::mem::size_of_val(&peer_address) as libc::socklen_t;
    let peer_result = unsafe {
        libc::getpeername(
            descriptor,
            (&mut peer_address as *mut libc::sockaddr_storage).cast(),
            &mut peer_address_len,
        )
    };
    if peer_result != 0 || peer_address_len == 0 {
        close_raw_descriptors(&descriptors);
        return Err(
            "VCS broker control handoff descriptor is not a connected response channel".to_string(),
        );
    }
    if unsafe { libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        close_raw_descriptors(&descriptors);
        return Err("VCS broker control handoff descriptor cannot be sealed".to_string());
    }
    Ok(unsafe { UnixStream::from_raw_fd(descriptor) })
}

fn send_one_shot_broker_stream(
    control: &UnixStream,
    response_stream: &UnixStream,
) -> Result<(), String> {
    let mut payload = [1_u8];
    let mut io = libc::iovec {
        iov_base: payload.as_mut_ptr().cast(),
        iov_len: payload.len(),
    };
    let descriptor_bytes = std::mem::size_of::<libc::c_int>() as libc::c_uint;
    let control_len = unsafe { libc::CMSG_SPACE(descriptor_bytes) as usize };
    let word = std::mem::size_of::<usize>();
    let mut ancillary = vec![0_usize; control_len.div_ceil(word)];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut io;
    message.msg_iovlen = 1;
    message.msg_control = ancillary.as_mut_ptr().cast();
    message.msg_controllen = control_len
        .try_into()
        .map_err(|_| "VCS broker control handoff buffer is too large".to_string())?;
    let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
    if header.is_null() {
        return Err("VCS broker control handoff header is unavailable".to_string());
    }
    unsafe {
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(descriptor_bytes) as _;
        *libc::CMSG_DATA(header).cast::<libc::c_int>() = response_stream.as_raw_fd();
    }
    let sent = unsafe { libc::sendmsg(control.as_raw_fd(), &message, 0) };
    if sent != 1 {
        return Err(format!(
            "VCS broker response channel handoff failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn close_raw_descriptors(descriptors: &[RawFd]) {
    for descriptor in descriptors {
        unsafe { libc::close(*descriptor) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorizedVcsBrokerRequest {
    request_id: Uuid,
    peer: VerifiedVcsBrokerPeer,
}

impl AuthorizedVcsBrokerRequest {
    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn peer(&self) -> VerifiedVcsBrokerPeer {
        self.peer
    }
}

pub async fn authorize_broker_request(
    pool: &sqlx::PgPool,
    request: &VcsBrokerRequest,
    peer: VerifiedVcsBrokerPeer,
) -> Result<AuthorizedVcsBrokerRequest, String> {
    let authorization = request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };

    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker capability transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_workspace_assert_capability(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker capability authorization failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker capability verification was ambiguous: {error}"))?;

    Ok(AuthorizedVcsBrokerRequest {
        request_id: request.request_id,
        peer,
    })
}

#[derive(Debug)]
struct VcsBrokerExistingPublication {
    request_id: Uuid,
    state: String,
    workspace_slug: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    successor_device: u64,
    successor_inode: u64,
}

async fn acquire_broker_workspace_lock<'a>(
    pool: &'a sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<sqlx::Transaction<'a, sqlx::Postgres>, String> {
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let lock_identity = format!(
        "{}:{}:{}:{}:{}",
        authorization.company_id,
        authorization.repository_id,
        authorization.repository_generation,
        match authorization.backend {
            VcsBackendKind::Git => "git",
            VcsBackendKind::Jujutsu => "jujutsu",
        },
        workspace.slug()
    );
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker workspace lock transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let acquired = sqlx::query_scalar::<_, bool>(
        "SELECT pg_try_advisory_xact_lock(hashtextextended($1, 6219273924708418379))",
    )
    .bind(lock_identity)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker workspace lock failed: {error}"))?;
    if !acquired {
        return Err("VCS broker workspace provision is already active".to_string());
    }
    Ok(transaction)
}

async fn classify_broker_provision(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<Option<VcsBrokerExistingPublication>, String> {
    if envelope.authorization.request_id != envelope.request.request_id {
        return Err("VCS broker replay authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker replay transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let row = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            String,
            String,
            Option<String>,
            i64,
            i64,
        ),
    >(
        r#"SELECT existing_request_id, existing_state, existing_workspace_slug,
                  existing_content_digest, existing_vcs_commit_id,
                  existing_vcs_change_id, existing_successor_device,
                  existing_successor_inode
             FROM company_vcs_broker_classify_provision(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker completed replay failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker replay commit was ambiguous: {error}"))?;
    row.map(
        |(request_id, state, slug, digest, commit, change, device, inode)| {
            let successor_device = u64::try_from(device)
                .map_err(|_| "VCS broker replay device identity is invalid".to_string())?;
            let successor_inode = u64::try_from(inode)
                .map_err(|_| "VCS broker replay inode identity is invalid".to_string())?;
            if successor_inode == 0 {
                return Err("VCS broker replay inode identity is invalid".to_string());
            }
            Ok(VcsBrokerExistingPublication {
                request_id,
                state,
                workspace_slug: slug,
                content_digest: digest,
                vcs_commit_id: commit,
                vcs_change_id: change,
                successor_device,
                successor_inode,
            })
        },
    )
    .transpose()
}

async fn mark_completed_broker_integrity_failure(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<(), String> {
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker integrity transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_mark_completed_integrity_failure(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'published_proof_drift')"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(
        i64::try_from(authorization.repository_generation).map_err(|_| {
            "VCS broker repository generation exceeds the database range".to_string()
        })?,
    )
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(
        i64::try_from(authorization.workspace_generation).map_err(|_| {
            "VCS broker workspace generation exceeds the database range".to_string()
        })?,
    )
    .bind(match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    })
    .bind(workspace.slug())
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker integrity evidence failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker integrity commit was ambiguous: {error}"))
}

async fn replay_or_reject_existing_broker_provision(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<Option<VcsBrokerResponse>, String> {
    let Some(existing) = classify_broker_provision(pool, envelope).await? else {
        return Ok(None);
    };
    if existing.request_id != envelope.request.request_id {
        return Err(
            "VCS broker workspace already exists; an explicit successor operation is required"
                .to_string(),
        );
    }
    if existing.state != "completed" {
        return Err("VCS broker request requires reconciliation before replay".to_string());
    }
    let workspace = vault.private_workspace_paths(envelope)?;
    let proof = (|| {
        validate_private_broker_directory(
            &workspace.published_root,
            vault.broker_uid,
            vault.broker_gid,
            "replayed publication",
        )?;
        let metadata = std::fs::symlink_metadata(&workspace.published_root)
            .map_err(|error| format!("VCS broker replay publication is unavailable: {error}"))?;
        if metadata.dev() != existing.successor_device
            || metadata.ino() != existing.successor_inode
            || digest_broker_content_root(&workspace.published_root)? != existing.content_digest
            || workspace
                .published_root
                .file_name()
                .and_then(|name| name.to_str())
                != Some(existing.workspace_slug.as_str())
        {
            return Err("VCS broker completed publication proof drifted".to_string());
        }
        Ok(())
    })();
    if let Err(error) = proof {
        mark_completed_broker_integrity_failure(pool, envelope).await?;
        return Err(error);
    }
    vault.remove_completed_stage(&workspace)?;
    VcsBrokerResponse::success(
        existing.request_id,
        &existing.workspace_slug,
        &existing.content_digest,
        &existing.vcs_commit_id,
        existing.vcs_change_id.as_deref(),
    )
    .map(Some)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VcsBrokerGovernedPublicationFault {
    None,
    #[cfg(test)]
    InitialTargetAppearsBeforeRename,
    #[cfg(test)]
    PublicationParentReplacedBeforeRename,
    #[cfg(test)]
    PreparedRootReplacedBeforeRename,
}

pub async fn publish_initial_content_governed(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
) -> Result<VcsBrokerInitialPublicationReceipt, String> {
    publish_initial_content_governed_inner(
        pool,
        vault,
        envelope,
        workspace,
        snapshot,
        VcsBrokerGovernedPublicationFault::None,
    )
    .await
}

#[cfg(test)]
async fn publish_initial_content_governed_with_fault(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
    fault: VcsBrokerGovernedPublicationFault,
) -> Result<VcsBrokerInitialPublicationReceipt, String> {
    publish_initial_content_governed_inner(pool, vault, envelope, workspace, snapshot, fault).await
}

async fn publish_initial_content_governed_inner(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
    fault: VcsBrokerGovernedPublicationFault,
) -> Result<VcsBrokerInitialPublicationReceipt, String> {
    #[cfg(not(test))]
    let _ = fault;
    if envelope.authorization.request_id != envelope.request.request_id
        || workspace.request_id != envelope.request.request_id
    {
        return Err("VCS broker governed publication identity does not match".to_string());
    }
    let prepared = vault.prepare_initial_content(workspace, snapshot)?;
    begin_broker_publication_ledger(
        pool,
        envelope,
        snapshot,
        &prepared.content_digest,
        prepared.successor_device,
        prepared.successor_inode,
        None,
    )
    .await?;
    #[cfg(test)]
    if fault == VcsBrokerGovernedPublicationFault::InitialTargetAppearsBeforeRename {
        std::fs::create_dir(&workspace.published_root).map_err(|error| {
            format!("VCS broker competing publication target injection failed: {error}")
        })?;
        std::fs::set_permissions(
            &workspace.published_root,
            std::fs::Permissions::from_mode(0o700),
        )
        .map_err(|error| format!("VCS broker competing target mode failed: {error}"))?;
        std::fs::write(
            workspace.published_root.join("attacker.txt"),
            "preserve-me\n",
        )
        .map_err(|error| format!("VCS broker competing target write failed: {error}"))?;
    }
    #[cfg(test)]
    if fault == VcsBrokerGovernedPublicationFault::PublicationParentReplacedBeforeRename {
        let displaced = vault
            .root
            .join(format!("published-displaced-{}", workspace.request_id));
        std::fs::rename(&vault.published, &displaced).map_err(|error| {
            format!("VCS broker publication parent displacement failed: {error}")
        })?;
        std::fs::create_dir(&vault.published).map_err(|error| {
            format!("VCS broker publication parent replacement failed: {error}")
        })?;
        std::fs::set_permissions(&vault.published, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("VCS broker replacement parent mode failed: {error}"))?;
    }
    #[cfg(test)]
    if fault == VcsBrokerGovernedPublicationFault::PreparedRootReplacedBeforeRename {
        let prepared_root = vault
            .published
            .join(format!(".publish-{}", workspace.request_id));
        let trusted_root = vault
            .published
            .join(format!(".trusted-prepared-{}", workspace.request_id));
        std::fs::rename(&prepared_root, &trusted_root)
            .map_err(|error| format!("VCS broker prepared-root displacement failed: {error}"))?;
        std::fs::create_dir(&prepared_root)
            .map_err(|error| format!("VCS broker prepared-root replacement failed: {error}"))?;
        std::fs::set_permissions(&prepared_root, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("VCS broker replacement root mode failed: {error}"))?;
        std::fs::write(prepared_root.join("attacker.txt"), "not-authorized\n")
            .map_err(|error| format!("VCS broker replacement root write failed: {error}"))?;
    }
    let receipt = match vault.promote_prepared_initial(workspace, prepared) {
        Ok(receipt) => receipt,
        Err(error) => {
            mark_broker_publication_reconciliation(
                pool,
                envelope,
                "filesystem_publication_unverified",
            )
            .await?;
            return Err(format!("VCS broker initial promotion failed: {error}"));
        }
    };
    record_broker_publication_published(pool, envelope).await?;
    complete_broker_publication_ledger(pool, envelope).await?;
    Ok(receipt)
}

pub async fn publish_successor_content_governed(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
) -> Result<VcsBrokerPublicationReceipt, String> {
    if envelope.authorization.request_id != envelope.request.request_id
        || workspace.request_id != envelope.request.request_id
    {
        return Err("VCS broker governed publication identity does not match".to_string());
    }
    let prepared = vault.prepare_successor_content(workspace, snapshot)?;
    begin_broker_publication_ledger(
        pool,
        envelope,
        snapshot,
        &prepared.content_digest,
        prepared.successor_device,
        prepared.successor_inode,
        Some((prepared.predecessor_device, prepared.predecessor_inode)),
    )
    .await?;
    let receipt = match vault.promote_prepared_successor(
        workspace,
        prepared,
        VcsBrokerPublicationFault::None,
    ) {
        Ok(receipt) => receipt,
        Err(promotion_error) => match vault.reconcile_successor_publication(workspace) {
            Ok(receipt) => receipt,
            Err(reconciliation_error) => {
                mark_broker_publication_reconciliation(
                    pool,
                    envelope,
                    "filesystem_publication_unverified",
                )
                .await?;
                return Err(format!(
                    "VCS broker successor promotion failed: {promotion_error}; reconciliation failed: {reconciliation_error}"
                ));
            }
        },
    };
    record_broker_publication_published(pool, envelope).await?;
    complete_broker_publication_ledger(pool, envelope).await?;
    Ok(receipt)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VcsBrokerLedgerFault {
    None,
    #[cfg(test)]
    LostSuccessfulCommit,
    #[cfg(test)]
    CommitFailureBeforeDurability,
}

const VCS_BROKER_RECOVERY_LOCK_NAMESPACE: i32 = 0x4853_4d56;
const VCS_BROKER_RECOVERY_LOCK_ID: i32 = 0x4252_4f4b;

pub struct VcsBrokerRecoverySession {
    connection: sqlx::pool::PoolConnection<sqlx::Postgres>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcsBrokerRecoveryReport {
    recovered: u64,
    reconciliation_required: u64,
}

impl VcsBrokerRecoveryReport {
    pub fn recovered(&self) -> u64 {
        self.recovered
    }

    pub fn reconciliation_required(&self) -> u64 {
        self.reconciliation_required
    }
}

impl std::fmt::Debug for VcsBrokerRecoverySession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerRecoverySession")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, sqlx::FromRow)]
struct VcsBrokerRecoveryRow {
    company_id: Uuid,
    request_id: Uuid,
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: i64,
    workspace_slug: String,
    backend: String,
    state: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    successor_device: i64,
    successor_inode: i64,
    predecessor_device: Option<i64>,
    predecessor_inode: Option<i64>,
    last_error_class: Option<String>,
}

#[derive(Debug)]
pub struct VcsBrokerRecoverablePublication {
    company_id: Uuid,
    request_id: Uuid,
    repository_id: Uuid,
    repository_generation: u64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: u64,
    workspace_slug: String,
    backend: VcsBackendKind,
    state: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    successor_device: u64,
    successor_inode: u64,
    predecessor_identity: Option<(u64, u64)>,
    last_error_class: Option<String>,
}

impl VcsBrokerRecoverablePublication {
    pub fn company_id(&self) -> Uuid {
        self.company_id
    }

    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn repository_id(&self) -> Uuid {
        self.repository_id
    }

    pub fn repository_generation(&self) -> u64 {
        self.repository_generation
    }

    pub fn task_id(&self) -> Uuid {
        self.task_id
    }

    pub fn run_id(&self) -> Uuid {
        self.run_id
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    pub fn workspace_generation(&self) -> u64 {
        self.workspace_generation
    }

    pub fn workspace_slug(&self) -> &str {
        &self.workspace_slug
    }

    pub fn backend(&self) -> VcsBackendKind {
        self.backend
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    pub fn vcs_commit_id(&self) -> &str {
        &self.vcs_commit_id
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }

    pub fn successor_identity(&self) -> (u64, u64) {
        (self.successor_device, self.successor_inode)
    }

    pub fn predecessor_identity(&self) -> Option<(u64, u64)> {
        self.predecessor_identity
    }

    pub fn last_error_class(&self) -> Option<&str> {
        self.last_error_class.as_deref()
    }
}

impl TryFrom<VcsBrokerRecoveryRow> for VcsBrokerRecoverablePublication {
    type Error = String;

    fn try_from(row: VcsBrokerRecoveryRow) -> Result<Self, Self::Error> {
        let repository_generation = u64::try_from(row.repository_generation)
            .map_err(|_| "VCS broker recovery repository generation is invalid".to_string())?;
        let workspace_generation = u64::try_from(row.workspace_generation)
            .map_err(|_| "VCS broker recovery workspace generation is invalid".to_string())?;
        let successor_device = u64::try_from(row.successor_device)
            .map_err(|_| "VCS broker recovery successor device is invalid".to_string())?;
        let successor_inode = u64::try_from(row.successor_inode)
            .map_err(|_| "VCS broker recovery successor inode is invalid".to_string())?;
        if repository_generation == 0 || successor_inode == 0 {
            return Err("VCS broker recovery identity is invalid".to_string());
        }
        let predecessor_identity = match (row.predecessor_device, row.predecessor_inode) {
            (None, None) => None,
            (Some(device), Some(inode)) => {
                let device = u64::try_from(device)
                    .map_err(|_| "VCS broker recovery predecessor device is invalid".to_string())?;
                let inode = u64::try_from(inode)
                    .map_err(|_| "VCS broker recovery predecessor inode is invalid".to_string())?;
                if inode == 0 {
                    return Err("VCS broker recovery predecessor inode is invalid".to_string());
                }
                Some((device, inode))
            }
            _ => return Err("VCS broker recovery predecessor identity is incomplete".to_string()),
        };
        let backend = match row.backend.as_str() {
            "git" => VcsBackendKind::Git,
            "jujutsu" => VcsBackendKind::Jujutsu,
            _ => return Err("VCS broker recovery backend is invalid".to_string()),
        };
        if !matches!(
            row.state.as_str(),
            "prepared" | "published" | "reconciliation_required" | "commit_outcome_unverified"
        ) {
            return Err("VCS broker recovery state is invalid".to_string());
        }
        if row.content_digest.len() != 64
            || !row
                .content_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("VCS broker recovery content digest is invalid".to_string());
        }
        let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
            row.company_id,
            row.repository_id,
        );
        let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            row.task_id,
            row.run_id,
            &row.agent_id,
            workspace_generation,
        )?;
        if workspace.slug() != row.workspace_slug {
            return Err("VCS broker recovery workspace slug is not deterministic".to_string());
        }
        validate_broker_snapshot_identity(
            backend,
            &row.vcs_commit_id,
            row.vcs_change_id.as_deref(),
        )?;
        Ok(Self {
            company_id: row.company_id,
            request_id: row.request_id,
            repository_id: row.repository_id,
            repository_generation,
            task_id: row.task_id,
            run_id: row.run_id,
            agent_id: row.agent_id,
            workspace_generation,
            workspace_slug: row.workspace_slug,
            backend,
            state: row.state,
            content_digest: row.content_digest,
            vcs_commit_id: row.vcs_commit_id,
            vcs_change_id: row.vcs_change_id,
            successor_device,
            successor_inode,
            predecessor_identity,
            last_error_class: row.last_error_class,
        })
    }
}

impl VcsBrokerRecoverySession {
    pub async fn acquire(pool: &sqlx::PgPool) -> Result<Self, String> {
        let mut connection = pool
            .acquire()
            .await
            .map_err(|error| format!("VCS broker recovery connection failed: {error}"))?;
        connection.close_on_drop();
        sqlx::query("SET ROLE hsm_vcs_broker")
            .execute(&mut *connection)
            .await
            .map_err(|error| format!("VCS broker recovery role is unavailable: {error}"))?;
        let acquired = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1, $2)")
            .bind(VCS_BROKER_RECOVERY_LOCK_NAMESPACE)
            .bind(VCS_BROKER_RECOVERY_LOCK_ID)
            .fetch_one(&mut *connection)
            .await
            .map_err(|error| format!("VCS broker recovery lock failed: {error}"))?;
        if !acquired {
            return Err("VCS broker startup recovery is already active".to_string());
        }
        Ok(Self { connection })
    }

    pub async fn load_batch(
        &mut self,
        limit: u16,
    ) -> Result<Vec<VcsBrokerRecoverablePublication>, String> {
        if limit == 0 || limit > 1000 {
            return Err("VCS broker recovery batch limit is invalid".to_string());
        }
        let rows = sqlx::query_as::<_, VcsBrokerRecoveryRow>(
            "SELECT * FROM company_vcs_broker_list_recoverable_publications($1)",
        )
        .bind(i32::from(limit) + 1)
        .fetch_all(&mut *self.connection)
        .await
        .map_err(|error| format!("VCS broker recovery enumeration failed: {error}"))?;
        if rows.len() > usize::from(limit) {
            return Err("VCS broker recovery backlog exceeds the bounded startup pass".to_string());
        }
        rows.into_iter().map(TryInto::try_into).collect()
    }

    pub async fn reconcile_all(
        &mut self,
        vault: &VcsBrokerVault,
        limit: u16,
    ) -> Result<VcsBrokerRecoveryReport, String> {
        let publications = self.load_batch(limit).await?;
        let mut report = VcsBrokerRecoveryReport::default();
        for publication in publications {
            let requires_published_transition =
                match (publication.state(), publication.last_error_class()) {
                    ("prepared" | "reconciliation_required", _) => Some(true),
                    ("published", _) => Some(false),
                    ("commit_outcome_unverified", Some("published_commit_outcome_unverified")) => {
                        Some(true)
                    }
                    ("commit_outcome_unverified", Some("completed_commit_outcome_unverified")) => {
                        Some(false)
                    }
                    _ => None,
                };
            let recovered = requires_published_transition
                .ok_or_else(|| "VCS broker startup recovery state is not provable".to_string())
                .and_then(|_| {
                    if publication.predecessor_identity().is_none() {
                        recover_initial_broker_publication(vault, &publication).and_then(
                            |receipt| {
                                if receipt.content_digest() != publication.content_digest()
                                    || receipt.vcs_commit_id() != publication.vcs_commit_id()
                                    || receipt.vcs_change_id() != publication.vcs_change_id()
                                {
                                    return Err("VCS broker recovered initial proof is ambiguous"
                                        .to_string());
                                }
                                Ok(())
                            },
                        )
                    } else {
                        recover_successor_broker_publication(vault, &publication).and_then(
                            |receipt| {
                                if receipt.content_digest() != publication.content_digest()
                                    || receipt.vcs_commit_id() != publication.vcs_commit_id()
                                    || receipt.vcs_change_id() != publication.vcs_change_id()
                                    || receipt.published_inode() != publication.successor_inode
                                    || Some(receipt.retired_inode())
                                        != publication
                                            .predecessor_identity()
                                            .map(|(_, inode)| inode)
                                {
                                    return Err(
                                        "VCS broker recovered successor proof is ambiguous"
                                            .to_string(),
                                    );
                                }
                                Ok(())
                            },
                        )
                    }
                });
            if recovered.is_err() {
                if publication.state() != "reconciliation_required" {
                    self.mark_reconciliation(&publication, "startup_filesystem_state_ambiguous")
                        .await?;
                }
                report.reconciliation_required = report
                    .reconciliation_required
                    .checked_add(1)
                    .ok_or_else(|| "VCS broker recovery counter overflowed".to_string())?;
                continue;
            }
            if requires_published_transition.unwrap_or(false) {
                self.record_published(&publication).await?;
            }
            self.complete(&publication).await?;
            report.recovered = report
                .recovered
                .checked_add(1)
                .ok_or_else(|| "VCS broker recovery counter overflowed".to_string())?;
        }
        self.cleanup_terminal_and_orphan_stages(vault).await?;
        Ok(report)
    }

    async fn cleanup_terminal_and_orphan_stages(
        &mut self,
        vault: &VcsBrokerVault,
    ) -> Result<(), String> {
        let mut stages = std::fs::read_dir(vault.staging_root())
            .map_err(|error| format!("VCS broker recovery staging scan failed: {error}"))?
            .map(|entry| {
                entry.map_err(|error| format!("VCS broker recovery stage failed: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        stages.sort_by_key(std::fs::DirEntry::file_name);
        if stages.len() > VCS_BROKER_MAX_STAGING_ENTRIES {
            return Err("VCS broker recovery staging quota is already exceeded".to_string());
        }
        for entry in stages {
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| format!("VCS broker recovery stage metadata failed: {error}"))?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err("VCS broker recovery found a non-directory stage".to_string());
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "VCS broker recovery stage name is not UTF-8".to_string())?;
            let request_id = name
                .strip_prefix("stage-")
                .ok_or_else(|| "VCS broker recovery stage name is invalid".to_string())?
                .parse::<Uuid>()
                .map_err(|_| "VCS broker recovery stage request ID is invalid".to_string())?;
            let state = sqlx::query_scalar::<_, String>(
                "SELECT company_vcs_broker_stage_cleanup_state($1)",
            )
            .bind(request_id)
            .fetch_one(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery stage lookup failed: {error}"))?;
            match state.as_str() {
                "orphan" | "completed" => vault.remove_stage_path(&entry.path())?,
                "prepared"
                | "published"
                | "reconciliation_required"
                | "commit_outcome_unverified" => {}
                "ambiguous" => {
                    return Err(
                        "VCS broker recovery stage request identity is ambiguous".to_string()
                    );
                }
                _ => return Err("VCS broker recovery stage state is invalid".to_string()),
            }
        }
        Ok(())
    }

    async fn record_published(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_record_published($1,$2,$3,$4,$5)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery published transition failed: {error}"))?;
        Ok(())
    }

    async fn complete(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_complete($1,$2,$3,$4,$5)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery completion failed: {error}"))?;
        Ok(())
    }

    async fn mark_reconciliation(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
        error_class: &str,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_mark_reconciliation($1,$2,$3,$4,$5,$6)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .bind(error_class)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery evidence failed: {error}"))?;
        Ok(())
    }
}

fn recovery_sql_identity(
    publication: &VcsBrokerRecoverablePublication,
) -> Result<(i64, i64), String> {
    Ok((
        i64::try_from(publication.successor_device)
            .map_err(|_| "VCS broker recovery successor device exceeds SQL range".to_string())?,
        i64::try_from(publication.successor_inode)
            .map_err(|_| "VCS broker recovery successor inode exceeds SQL range".to_string())?,
    ))
}

fn reconstruct_broker_recovery_workspace(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerPrivateWorkspace, String> {
    let stage_root = vault
        .staging
        .join(format!("stage-{}", publication.request_id));
    let metadata_root = stage_root.join("metadata");
    let worktree_root = stage_root.join("worktree");
    for (path, label) in [
        (&stage_root, "recovery staging entry"),
        (&metadata_root, "recovery staging metadata"),
        (&worktree_root, "recovery staging worktree"),
    ] {
        validate_private_broker_directory(path, vault.broker_uid, vault.broker_gid, label)?;
    }
    let mut repository_hasher = Sha256::new();
    repository_hasher.update(publication.company_id.as_bytes());
    repository_hasher.update(publication.repository_id.as_bytes());
    repository_hasher.update(publication.repository_generation.to_be_bytes());
    repository_hasher.update(match publication.backend {
        VcsBackendKind::Git => b"git".as_slice(),
        VcsBackendKind::Jujutsu => b"jujutsu".as_slice(),
    });
    Ok(VcsBrokerPrivateWorkspace {
        request_id: publication.request_id,
        backend: publication.backend,
        repository_root: vault
            .repositories
            .join(format!("repository-{:x}", repository_hasher.finalize())),
        stage_root,
        metadata_root,
        worktree_root,
        published_root: vault.published.join(&publication.workspace_slug),
    })
}

fn recover_initial_broker_publication(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerInitialPublicationReceipt, String> {
    let workspace = reconstruct_broker_recovery_workspace(vault, publication)?;
    let prepared_root = vault
        .published
        .join(format!(".publish-{}", publication.request_id));
    let published_exists = std::fs::symlink_metadata(&workspace.published_root).is_ok();
    let prepared_exists = std::fs::symlink_metadata(&prepared_root).is_ok();
    if published_exists {
        if prepared_exists {
            return Err("VCS broker initial recovery has two successor candidates".to_string());
        }
        verify_published_broker_recovery(vault, publication)?;
        return Ok(VcsBrokerInitialPublicationReceipt {
            published_root: workspace.published_root,
            content_digest: publication.content_digest.clone(),
            vcs_commit_id: publication.vcs_commit_id.clone(),
            vcs_change_id: publication.vcs_change_id.clone(),
        });
    }
    if !prepared_exists {
        return Err("VCS broker initial recovery successor is unavailable".to_string());
    }
    validate_private_broker_directory(
        &prepared_root,
        vault.broker_uid,
        vault.broker_gid,
        "recovery prepared publication",
    )?;
    let prepared_metadata = std::fs::symlink_metadata(&prepared_root)
        .map_err(|error| format!("VCS broker recovery successor metadata failed: {error}"))?;
    if prepared_metadata.dev() != publication.successor_device
        || prepared_metadata.ino() != publication.successor_inode
        || digest_broker_content_root(&prepared_root)? != publication.content_digest
    {
        return Err("VCS broker initial recovery successor proof is ambiguous".to_string());
    }
    let publication_directory = open_broker_directory(&vault.published, "publication parent")?;
    let published_name = direct_child_c_string(
        &workspace.published_root,
        &vault.published,
        "published workspace",
    )?;
    let prepared_name =
        direct_child_c_string(&prepared_root, &vault.published, "prepared publication")?;
    vault.promote_prepared_initial(
        &workspace,
        VcsBrokerPreparedInitial {
            publication_directory,
            prepared_root,
            published_name,
            prepared_name,
            successor_device: publication.successor_device,
            successor_inode: publication.successor_inode,
            content_digest: publication.content_digest.clone(),
            snapshot: VcsBrokerVerifiedSnapshot {
                backend: publication.backend,
                commit_id: publication.vcs_commit_id.clone(),
                change_id: publication.vcs_change_id.clone(),
            },
        },
    )
}

fn recover_successor_broker_publication(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerPublicationReceipt, String> {
    let workspace = reconstruct_broker_recovery_workspace(vault, publication)?;
    let intent = read_broker_publication_intent(&workspace)?;
    let predecessor_identity = publication
        .predecessor_identity
        .ok_or_else(|| "VCS broker successor recovery predecessor is unavailable".to_string())?;
    if intent.version != 1
        || intent.request_id != publication.request_id
        || (intent.predecessor_device, intent.predecessor_inode) != predecessor_identity
        || intent.successor_device != publication.successor_device
        || intent.successor_inode != publication.successor_inode
        || intent.content_digest != publication.content_digest
        || intent.backend != publication.backend
        || intent.vcs_commit_id != publication.vcs_commit_id
        || intent.vcs_change_id != publication.vcs_change_id
    {
        return Err("VCS broker successor recovery intent does not match ledger proof".to_string());
    }
    vault.reconcile_successor_publication(&workspace)
}

fn verify_published_broker_recovery(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<(), String> {
    let published_root = vault.published.join(&publication.workspace_slug);
    validate_private_broker_directory(
        &published_root,
        vault.broker_uid,
        vault.broker_gid,
        "recovery published workspace",
    )?;
    let metadata = std::fs::symlink_metadata(&published_root)
        .map_err(|error| format!("VCS broker recovery publication metadata failed: {error}"))?;
    if metadata.dev() != publication.successor_device
        || metadata.ino() != publication.successor_inode
        || digest_broker_content_root(&published_root)? != publication.content_digest
    {
        return Err("VCS broker recovered publication proof is ambiguous".to_string());
    }
    Ok(())
}

/// End-to-end governed clone provisioning: materializes an isolated copy-on-write
/// clone of a published parent workspace, then registers it in the durable ledger
/// under the clone's own scoped capability. If ledger registration fails, the
/// just-materialized clone is torn down so no ungoverned published workspace is
/// left behind (full concurrent clone/teardown race handling is a later slice).
/// Returns the clone receipt (slug, backend, digest, identity).
pub async fn provision_governed_workspace_clone(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<VcsBrokerCloneReceipt, String> {
    let receipt = vault.clone_published_workspace(
        &request.parent_slug,
        &request.clone_slug,
        request.force_fallback,
    )?;
    // Parent lineage for the ledger: the parent published workspace is stable
    // across the clone (cloning never mutates it).
    let parent_root = vault.published_root().join(&request.parent_slug);
    let parent = std::fs::symlink_metadata(&parent_root)
        .map_err(|error| format!("VCS broker clone parent lineage stat failed: {error}"))?;
    if let Err(error) =
        register_workspace_clone_ledger(pool, request, &receipt, parent.dev(), parent.ino()).await
    {
        // Registration was refused (e.g. missing clone capability): remove the
        // ungoverned clone so the filesystem and ledger stay consistent.
        let _ = vault.remove_published_workspace(&request.clone_slug);
        return Err(error);
    }
    Ok(receipt)
}

/// Registers a materialized clone in the durable ledger through the governed
/// broker role: SET LOCAL ROLE hsm_vcs_broker, then the capability-asserting
/// SECURITY DEFINER function. A missing or expired clone capability is refused
/// there, and the whole write rolls back.
async fn register_workspace_clone_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    receipt: &VcsBrokerCloneReceipt,
    parent_device: u64,
    parent_inode: u64,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let parent_device = i64::try_from(parent_device)
        .map_err(|_| "VCS broker clone parent device exceeds the database range".to_string())?;
    let parent_inode = i64::try_from(parent_inode)
        .map_err(|_| "VCS broker clone parent inode exceeds the database range".to_string())?;
    let clone_device = i64::try_from(receipt.device())
        .map_err(|_| "VCS broker clone device exceeds the database range".to_string())?;
    let clone_inode = i64::try_from(receipt.inode())
        .map_err(|_| "VCS broker clone inode exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker clone ledger transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_register_workspace_clone(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.parent_slug.as_str())
    .bind(request.clone_slug.as_str())
    .bind(receipt.backend().slug())
    .bind(receipt.content_digest())
    .bind(parent_device)
    .bind(parent_inode)
    .bind(clone_device)
    .bind(clone_inode)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone ledger registration failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone ledger commit failed: {error}"))?;
    Ok(())
}

/// Governed teardown of a provisioned clone: transitions the ledger row to
/// torn_down (recording the retirement authoritatively) and then removes the
/// published clone directory. Ledger-first, so the ledger never claims a live
/// clone that is already gone; a filesystem removal that fails after the ledger
/// transition leaves an orphan dir for a later reconciliation sweep rather than a
/// ledger that over-claims a live clone. Idempotent.
pub async fn deprovision_governed_workspace_clone(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<(), String> {
    teardown_workspace_clone_ledger(pool, request).await?;
    vault.remove_published_workspace(&request.clone_slug)?;
    Ok(())
}

/// Transitions a clone's ledger row to torn_down through the governed broker
/// role: SET LOCAL ROLE hsm_vcs_broker, then the capability-asserting SECURITY
/// DEFINER teardown function. Idempotent for an already torn-down clone.
async fn teardown_workspace_clone_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker clone teardown transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_teardown_workspace_clone(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.clone_slug.as_str())
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone ledger teardown failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone teardown commit failed: {error}"))?;
    Ok(())
}

async fn begin_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
) -> Result<(), String> {
    begin_broker_publication_ledger_inner(
        pool,
        envelope,
        snapshot,
        content_digest,
        successor_device,
        successor_inode,
        predecessor,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
async fn begin_broker_publication_ledger_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    begin_broker_publication_ledger_inner(
        pool,
        envelope,
        snapshot,
        content_digest,
        successor_device,
        successor_inode,
        predecessor,
        fault,
    )
    .await
}

async fn begin_broker_publication_ledger_inner(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    #[cfg(not(test))]
    let _ = fault;
    if envelope.authorization.request_id != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    if snapshot.backend != authorization.backend {
        return Err("VCS broker publication snapshot backend does not match request".to_string());
    }
    if content_digest.len() != 64
        || !content_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || successor_inode == 0
        || predecessor.is_some_and(|(_, inode)| inode == 0)
    {
        return Err("VCS broker publication ledger evidence is invalid".to_string());
    }
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let successor_device = i64::try_from(successor_device)
        .map_err(|_| "VCS broker successor device exceeds the database range".to_string())?;
    let successor_inode = i64::try_from(successor_inode)
        .map_err(|_| "VCS broker successor inode exceeds the database range".to_string())?;
    let (predecessor_device, predecessor_inode) = match predecessor {
        Some((device, inode)) => (
            Some(i64::try_from(device).map_err(|_| {
                "VCS broker predecessor device exceeds the database range".to_string()
            })?),
            Some(i64::try_from(inode).map_err(|_| {
                "VCS broker predecessor inode exceeds the database range".to_string()
            })?),
        ),
        None => (None, None),
    };
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_prepare_publication(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .bind(content_digest)
    .bind(&snapshot.commit_id)
    .bind(snapshot.change_id.as_deref())
    .bind(successor_device)
    .bind(successor_inode)
    .bind(predecessor_device)
    .bind(predecessor_inode)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker publication prepare failed: {error}"))?;
    #[cfg(test)]
    let injected_commit_failure = fault == VcsBrokerLedgerFault::CommitFailureBeforeDurability;
    #[cfg(not(test))]
    let injected_commit_failure = false;
    let commit_result = if injected_commit_failure {
        transaction.rollback().await
    } else {
        transaction.commit().await
    };
    #[cfg(test)]
    let injected_lost_result = fault == VcsBrokerLedgerFault::LostSuccessfulCommit;
    #[cfg(not(test))]
    let injected_lost_result = false;
    if commit_result.is_ok() && !injected_lost_result && !injected_commit_failure {
        return Ok(());
    }
    let verified = verify_prepared_broker_publication(
        pool,
        envelope,
        snapshot,
        content_digest,
        repository_generation,
        workspace_generation,
        backend,
        workspace.slug(),
        successor_device,
        successor_inode,
        predecessor_device,
        predecessor_inode,
    )
    .await?;
    if verified {
        Ok(())
    } else {
        Err(match commit_result {
            Ok(()) => "VCS broker publication prepare result was lost and exact durability could not be verified".to_string(),
            Err(error) => format!(
                "VCS broker publication prepare commit was ambiguous and exact durability could not be verified: {error}"
            ),
        })
    }
}

#[allow(clippy::too_many_arguments)]
async fn verify_prepared_broker_publication(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    successor_device: i64,
    successor_inode: i64,
    predecessor_device: Option<i64>,
    predecessor_inode: Option<i64>,
) -> Result<bool, String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication verification failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let verified = sqlx::query_scalar::<_, bool>(
        r#"SELECT company_vcs_broker_verify_prepared_publication(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(content_digest)
    .bind(&snapshot.commit_id)
    .bind(snapshot.change_id.as_deref())
    .bind(successor_device)
    .bind(successor_inode)
    .bind(predecessor_device)
    .bind(predecessor_inode)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker publication verification failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker publication verification commit was ambiguous: {error}")
    })?;
    Ok(verified)
}

#[derive(Clone, Copy)]
enum VcsBrokerPublicationTransition {
    Published,
    Completed,
}

async fn record_broker_publication_published(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Published,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
async fn record_broker_publication_published_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Published,
        fault,
    )
    .await
}

async fn complete_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Completed,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
async fn complete_broker_publication_ledger_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Completed,
        fault,
    )
    .await
}

async fn mark_broker_publication_reconciliation(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    error_class: &str,
) -> Result<(), String> {
    if error_class.is_empty()
        || error_class.len() > 128
        || !error_class
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("VCS broker reconciliation error class is invalid".to_string());
    }
    if envelope.authorization.request_id != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker reconciliation transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_mark_publication_reconciliation(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .bind(error_class)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker reconciliation evidence failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker reconciliation evidence commit was ambiguous: {error}")
    })
}

async fn transition_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    transition: VcsBrokerPublicationTransition,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    #[cfg(not(test))]
    let _ = fault;
    if envelope.authorization.request_id != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let (query, label) = match transition {
        VcsBrokerPublicationTransition::Published => (
            r#"SELECT company_vcs_broker_record_publication_published(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
            "published",
        ),
        VcsBrokerPublicationTransition::Completed => (
            r#"SELECT company_vcs_broker_complete_publication(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
            "completed",
        ),
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication {label} transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(query)
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(envelope.request.request_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(backend)
        .bind(workspace.slug())
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker publication {label} transition failed: {error}"))?;
    #[cfg(test)]
    let injected_commit_failure = fault == VcsBrokerLedgerFault::CommitFailureBeforeDurability;
    #[cfg(not(test))]
    let injected_commit_failure = false;
    let commit_result = if injected_commit_failure {
        transaction.rollback().await
    } else {
        transaction.commit().await
    };
    #[cfg(test)]
    let injected_lost_result = fault == VcsBrokerLedgerFault::LostSuccessfulCommit;
    #[cfg(not(test))]
    let injected_lost_result = false;
    if commit_result.is_ok() && !injected_lost_result && !injected_commit_failure {
        return Ok(());
    }
    let verified = verify_broker_publication_state(
        pool,
        envelope,
        repository_generation,
        workspace_generation,
        backend,
        workspace.slug(),
        label,
    )
    .await?;
    if verified {
        Ok(())
    } else {
        mark_broker_publication_commit_unverified(
            pool,
            envelope,
            repository_generation,
            workspace_generation,
            backend,
            workspace.slug(),
            label,
        )
        .await?;
        Err(match commit_result {
            Ok(()) => format!(
                "VCS broker publication {label} result was lost and exact durability could not be verified"
            ),
            Err(error) => format!(
                "VCS broker publication {label} commit was ambiguous and exact durability could not be verified: {error}"
            ),
        })
    }
}

async fn mark_broker_publication_commit_unverified(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    transition: &str,
) -> Result<(), String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker commit reconciliation failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_mark_publication_commit_unverified(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(transition)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker commit reconciliation evidence failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker commit reconciliation evidence was ambiguous: {error}")
    })
}

async fn verify_broker_publication_state(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    expected_state: &str,
) -> Result<bool, String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker state verification failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let verified = sqlx::query_scalar::<_, bool>(
        r#"SELECT company_vcs_broker_verify_publication_state(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(expected_state)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker state verification failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker state verification commit was ambiguous: {error}"))?;
    Ok(verified)
}

#[derive(Debug)]
pub struct AuthorizedVcsBrokerEnvelope {
    request: VcsBrokerRequest,
    authorization: AuthorizedVcsBrokerRequest,
}

#[derive(Debug)]
pub struct VcsBrokerRepositorySource {
    canonical_root: PathBuf,
    backend: VcsBackendKind,
    root_device: i64,
    root_inode: i64,
    generation: i64,
    source_content_digest: String,
}

pub struct VcsBrokerRepositoryHandle {
    source_root: PathBuf,
    directory: std::fs::File,
    root_device: i64,
    root_inode: i64,
    source_content_digest: String,
}

impl VcsBrokerRepositoryHandle {
    pub fn source_root(&self) -> &Path {
        &self.source_root
    }

    pub fn directory(&self) -> &std::fs::File {
        &self.directory
    }
}

impl std::fmt::Debug for VcsBrokerRepositoryHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerRepositoryHandle")
            .field("source_root", &self.source_root)
            .field("root_device", &self.root_device)
            .field("root_inode", &self.root_inode)
            .finish_non_exhaustive()
    }
}

impl VcsBrokerRepositorySource {
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    pub fn backend(&self) -> VcsBackendKind {
        self.backend
    }

    pub fn root_device(&self) -> i64 {
        self.root_device
    }

    pub fn root_inode(&self) -> i64 {
        self.root_inode
    }

    pub fn generation(&self) -> i64 {
        self.generation
    }

    pub fn source_content_digest(&self) -> &str {
        &self.source_content_digest
    }
}

pub fn digest_registered_repository_source(source: &Path) -> Result<String, String> {
    let canonical = source.canonicalize().map_err(|error| {
        format!("VCS broker repository source cannot be canonicalized: {error}")
    })?;
    if canonical != source {
        return Err("VCS broker repository source digest requires a canonical path".to_string());
    }
    let metadata = std::fs::symlink_metadata(&canonical)
        .map_err(|error| format!("VCS broker repository source is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("VCS broker repository source must be a non-symlink directory".to_string());
    }
    let directory = std::fs::File::open(&canonical)
        .map_err(|error| format!("VCS broker repository source cannot be pinned: {error}"))?;
    let temporary = tempfile::tempdir()
        .map_err(|error| format!("VCS broker source digest staging failed: {error}"))?;
    let snapshot = temporary.path().join("snapshot");
    std::fs::create_dir(&snapshot)
        .map_err(|error| format!("VCS broker source digest staging failed: {error}"))?;
    let mut budget = BrokerContentBudget::default();
    copy_pinned_repository_tree(directory.as_raw_fd(), &snapshot, Path::new(""), &mut budget)?;
    digest_broker_content_root(&snapshot)
}

pub fn open_broker_repository_source(
    source: &VcsBrokerRepositorySource,
) -> Result<VcsBrokerRepositoryHandle, String> {
    let before = std::fs::symlink_metadata(&source.canonical_root)
        .map_err(|error| format!("VCS broker repository source is unavailable: {error}"))?;
    if !before.is_dir() || before.file_type().is_symlink() {
        return Err("VCS broker repository source must be a non-symlink directory".to_string());
    }
    let canonical = source.canonical_root.canonicalize().map_err(|error| {
        format!("VCS broker repository source cannot be canonicalized: {error}")
    })?;
    if canonical != source.canonical_root {
        return Err(
            "VCS broker repository source is not the registered canonical path".to_string(),
        );
    }
    let directory = std::fs::File::open(&canonical)
        .map_err(|error| format!("VCS broker repository source cannot be pinned: {error}"))?;
    let pinned = directory.metadata().map_err(|error| {
        format!("VCS broker repository source identity is unavailable: {error}")
    })?;
    let root_device = i64::try_from(pinned.dev())
        .map_err(|_| "VCS broker repository device exceeds the database range".to_string())?;
    let root_inode = i64::try_from(pinned.ino())
        .map_err(|_| "VCS broker repository inode exceeds the database range".to_string())?;
    if root_device != source.root_device || root_inode != source.root_inode {
        return Err(
            "VCS broker repository source identity does not match registration".to_string(),
        );
    }
    let after = std::fs::symlink_metadata(&canonical)
        .map_err(|error| format!("VCS broker repository source recheck failed: {error}"))?;
    let after_device = i64::try_from(after.dev())
        .map_err(|_| "VCS broker repository device exceeds the database range".to_string())?;
    let after_inode = i64::try_from(after.ino())
        .map_err(|_| "VCS broker repository inode exceeds the database range".to_string())?;
    if after.file_type().is_symlink() || after_device != root_device || after_inode != root_inode {
        return Err("VCS broker repository source changed while it was pinned".to_string());
    }
    Ok(VcsBrokerRepositoryHandle {
        source_root: canonical,
        directory,
        root_device,
        root_inode,
        source_content_digest: source.source_content_digest.clone(),
    })
}

impl AuthorizedVcsBrokerEnvelope {
    pub fn request(&self) -> &VcsBrokerRequest {
        &self.request
    }

    pub fn authorization(&self) -> &AuthorizedVcsBrokerRequest {
        &self.authorization
    }
}

pub async fn resolve_broker_repository_source(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<VcsBrokerRepositorySource, String> {
    if envelope.authorization.request_id != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let expected_backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker repository transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let row = sqlx::query_as::<_, (String, String, i64, i64, i64, String)>(
        r#"SELECT canonical_root, backend, root_device, root_inode, generation,
                  source_content_digest
           FROM company_vcs_broker_resolve_repository(
             $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(expected_backend)
    .bind(workspace.slug())
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker repository resolution failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker repository resolution was ambiguous: {error}"))?;
    let backend = match row.1.as_str() {
        "git" => VcsBackendKind::Git,
        "jujutsu" => VcsBackendKind::Jujutsu,
        _ => return Err("VCS broker repository backend is invalid".to_string()),
    };
    let canonical_root = PathBuf::from(row.0);
    if !canonical_root.is_absolute()
        || backend != authorization.backend
        || row.4 != repository_generation
        || row.2 < 0
        || row.3 <= 0
        || row.5.len() != 64
        || !row
            .5
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err("VCS broker repository registration is invalid".to_string());
    }
    Ok(VcsBrokerRepositorySource {
        canonical_root,
        backend,
        root_device: row.2,
        root_inode: row.3,
        generation: row.4,
        source_content_digest: row.5,
    })
}

pub async fn receive_authorized_broker_request(
    pool: &sqlx::PgPool,
    stream: &mut UnixStream,
    peer_policy: &VcsBrokerPeerPolicy,
) -> Result<AuthorizedVcsBrokerEnvelope, String> {
    let peer = verify_broker_peer(stream, peer_policy)?;
    receive_authorized_broker_request_for_peer(pool, stream, peer).await
}

async fn receive_authorized_broker_request_for_peer(
    pool: &sqlx::PgPool,
    stream: &mut UnixStream,
    peer: VerifiedVcsBrokerPeer,
) -> Result<AuthorizedVcsBrokerEnvelope, String> {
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
            return Err("VCS broker control connection contains more than one request".to_string());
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
    let request = VcsBrokerRequest::from_json(value)?;
    let authorization = authorize_broker_request(pool, &request, peer).await?;
    Ok(AuthorizedVcsBrokerEnvelope {
        request,
        authorization,
    })
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
fn unix_peer_identity(stream: &UnixStream) -> Result<VerifiedVcsBrokerPeer, String> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: getpeereid only writes the two initialized output scalars and the
    // descriptor remains borrowed from `stream` for the duration of the call.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if result != 0 {
        return Err(format!(
            "VCS broker peer credentials are unavailable: {}",
            std::io::Error::last_os_error()
        ));
    }
    #[cfg(target_os = "macos")]
    {
        const LOCAL_PEERTOKEN: libc::c_int = 0x006;
        let mut token = [0_u32; 8];
        let mut token_length = std::mem::size_of_val(&token) as libc::socklen_t;
        let token_result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_LOCAL,
                LOCAL_PEERTOKEN,
                token.as_mut_ptr().cast(),
                &mut token_length,
            )
        };
        if token_result != 0 || token_length as usize != std::mem::size_of_val(&token) {
            return Err(format!(
                "VCS broker peer audit token is unavailable: {}",
                std::io::Error::last_os_error()
            ));
        }
        if token[1] != uid as u32 || token[2] != gid as u32 || token[5] == 0 || token[7] == 0 {
            return Err("VCS broker peer audit token contradicts peer credentials".to_string());
        }
        Ok(VerifiedVcsBrokerPeer {
            uid: uid as u32,
            gid: gid as u32,
            pid: token[5],
            pid_version: token[7],
        })
    }
    #[cfg(not(target_os = "macos"))]
    Ok(VerifiedVcsBrokerPeer {
        uid: uid as u32,
        gid: gid as u32,
        pid: 0,
        pid_version: 0,
    })
}

#[cfg(target_os = "linux")]
fn unix_peer_identity(stream: &UnixStream) -> Result<VerifiedVcsBrokerPeer, String> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `length` bytes into the correctly sized
    // ucred value while the borrowed Unix socket descriptor remains valid.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    if result != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
        return Err(format!(
            "VCS broker peer credentials are unavailable: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(VerifiedVcsBrokerPeer {
        uid: credentials.uid,
        gid: credentials.gid,
        pid: u32::try_from(credentials.pid)
            .map_err(|_| "VCS broker peer PID is invalid".to_string())?,
        pid_version: 0,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerRequest {
    protocol_version: u16,
    request_id: Uuid,
    authorization: VcsBrokerAuthorization,
    operation: VcsBrokerOperation,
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
    #[serde(deserialize_with = "deserialize_mutation_capability")]
    capability_hash: VcsWorkspaceMutationCapability,
    company_id: Uuid,
    repository_id: Uuid,
    repository_generation: u64,
    task_id: Uuid,
    run_id: Uuid,
    #[serde(deserialize_with = "deserialize_agent_id")]
    agent_id: String,
    workspace_generation: u64,
    backend: VcsBackendKind,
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
            OperationKind::ProvisionWorkspace => Err(serde::de::Error::custom(
                "provision_workspace does not accept rewind fields",
            )),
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
    VcsWorkspaceMutationCapability::from_bearer_hash(&value).map_err(serde::de::Error::custom)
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

#[cfg(test)]
mod tests {
    use super::{
        authorize_broker_request, open_broker_repository_source, receive_authorized_broker_request,
        resolve_broker_repository_source, verify_broker_peer, VcsBrokerClient, VcsBrokerOperation,
        VcsBrokerPeerPolicy, VcsBrokerRequest, VcsBrokerServer, VcsBrokerVault,
    };
    use crate::company_os::vcs_backend::VcsBackendKind;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;
    use std::io::{BufRead, BufReader, Read, Seek, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::{fs::symlink, fs::PermissionsExt};
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    fn request_json() -> serde_json::Value {
        json!({
            "protocol_version": 2,
            "request_id": "11111111-1111-4111-8111-111111111111",
            "authorization": {
                "capability_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "company_id": "22222222-2222-4222-8222-222222222222",
                "repository_id": "33333333-3333-4333-8333-333333333333",
                "repository_generation": 7,
                "task_id": "44444444-4444-4444-8444-444444444444",
                "run_id": "55555555-5555-4555-8555-555555555555",
                "agent_id": "codex-worker-01",
                "workspace_generation": 3,
                "backend": "git"
            },
            "operation": { "kind": "provision_workspace" }
        })
    }

    #[test]
    fn broker_protocol_accepts_only_scoped_identifiers() {
        let request = VcsBrokerRequest::from_json(request_json()).unwrap();

        assert_eq!(request.protocol_version(), 2);
        assert!(matches!(
            request.operation(),
            VcsBrokerOperation::ProvisionWorkspace
        ));
        assert_eq!(request.authorization().agent_id(), "codex-worker-01");
    }

    #[test]
    fn broker_protocol_accepts_only_opaque_rewind_identities() {
        let snapshot_id = Uuid::new_v4();
        let mut checkpoint = request_json();
        checkpoint["operation"] = json!({
            "kind": "checkpoint_rewind",
            "snapshot_id": snapshot_id,
            "phase_boundary": "execute"
        });
        let request = VcsBrokerRequest::from_json(checkpoint).unwrap();
        assert!(matches!(
            request.operation(),
            VcsBrokerOperation::CheckpointRewind {
                snapshot_id: observed,
                phase_boundary: crate::company_os::vcs_workspace_ledger::VcsRewindPhaseBoundary::Execute,
            } if *observed == snapshot_id
        ));

        let mut restore = request_json();
        restore["operation"] = json!({
            "kind": "restore_rewind",
            "snapshot_id": snapshot_id
        });
        let request = VcsBrokerRequest::from_json(restore).unwrap();
        assert!(matches!(
            request.operation(),
            VcsBrokerOperation::RestoreRewind { snapshot_id: observed } if *observed == snapshot_id
        ));

        let mut raw_path = request_json();
        raw_path["operation"] = json!({
            "kind": "restore_rewind",
            "snapshot_id": snapshot_id,
            "snapshot_path": "/tmp/attacker-controlled"
        });
        assert!(VcsBrokerRequest::from_json(raw_path)
            .unwrap_err()
            .contains("unknown field"));
    }

    #[test]
    fn broker_protocol_rejects_legacy_v1_even_inside_a_control_handoff() {
        let mut legacy = request_json();
        legacy["protocol_version"] = json!(1);

        let error = VcsBrokerRequest::from_json(legacy).unwrap_err();

        assert!(error.contains("unsupported VCS broker protocol version"));
    }

    #[test]
    fn broker_protocol_rejects_caller_supplied_paths_at_every_level() {
        for (level, key) in [
            ("", "socket_path"),
            ("authorization", "repository_root"),
            ("operation", "workspace_parent"),
        ] {
            let mut value = request_json();
            if level.is_empty() {
                value[key] = json!("/tmp/attacker-controlled");
            } else {
                value[level][key] = json!("/tmp/attacker-controlled");
            }

            let error = VcsBrokerRequest::from_json(value).unwrap_err();
            assert!(
                error.contains("unknown field"),
                "{level}.{key} was not rejected as an unknown field: {error}"
            );
        }
    }

    #[test]
    fn broker_protocol_rejects_path_shaped_agent_ids_and_capability_leaks() {
        let mut path_agent = request_json();
        path_agent["authorization"]["agent_id"] = json!("../../outside");
        assert!(VcsBrokerRequest::from_json(path_agent).is_err());

        let request = VcsBrokerRequest::from_json(request_json()).unwrap();
        let debug = format!("{request:?}");
        assert!(!debug.contains(&"a".repeat(64)));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn broker_accepts_only_the_configured_unix_peer_identity() {
        let (server, _client) = UnixStream::pair().unwrap();
        let process = std::fs::metadata(".").unwrap();
        let policy = VcsBrokerPeerPolicy::new(process.uid(), process.gid()).unwrap();

        let verified = verify_broker_peer(&server, &policy).unwrap();
        assert_eq!(verified.uid(), process.uid());
        assert_eq!(verified.gid(), process.gid());
        assert_eq!(verified.pid(), unsafe { libc::getpid() } as u32);
        #[cfg(target_os = "macos")]
        assert!(verified.pid_version() > 0);

        let wrong_uid = process.uid().checked_add(1).unwrap();
        let wrong_policy = VcsBrokerPeerPolicy::new(wrong_uid, process.gid()).unwrap();
        let error = verify_broker_peer(&server, &wrong_policy).unwrap_err();
        assert!(error.contains("peer identity is not authorized"));
    }

    fn send_test_descriptors(control: &UnixStream, descriptors: &[libc::c_int]) {
        let mut payload = [1_u8];
        let mut io = libc::iovec {
            iov_base: payload.as_mut_ptr().cast(),
            iov_len: payload.len(),
        };
        let descriptor_bytes = std::mem::size_of_val(descriptors) as libc::c_uint;
        let control_len = unsafe { libc::CMSG_SPACE(descriptor_bytes) as usize };
        let word = std::mem::size_of::<usize>();
        let mut ancillary = vec![0_usize; control_len.div_ceil(word)];
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut io;
        message.msg_iovlen = 1;
        message.msg_control = ancillary.as_mut_ptr().cast();
        message.msg_controllen = control_len.try_into().unwrap();
        let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
        assert!(!header.is_null());
        unsafe {
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(descriptor_bytes) as _;
            std::ptr::copy_nonoverlapping(
                descriptors.as_ptr(),
                libc::CMSG_DATA(header).cast::<libc::c_int>(),
                descriptors.len(),
            );
        }
        assert_eq!(
            unsafe { libc::sendmsg(control.as_raw_fd(), &message, 0) },
            1
        );
    }

    #[test]
    fn broker_control_handoff_accepts_exactly_one_stream_descriptor() {
        let (control_server, control_client) = UnixStream::pair().unwrap();
        let (donated, mut agent_side) = UnixStream::pair().unwrap();
        send_test_descriptors(&control_client, &[donated.as_raw_fd()]);

        let mut received = super::receive_one_shot_broker_stream(&control_server).unwrap();
        assert_ne!(
            unsafe { libc::fcntl(received.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
            0
        );
        received.write_all(b"proof").unwrap();
        let mut proof = [0_u8; 5];
        agent_side.read_exact(&mut proof).unwrap();

        assert_eq!(&proof, b"proof");
    }

    #[test]
    fn broker_control_handoff_rejects_missing_extra_and_non_socket_descriptors() {
        let (missing_server, mut missing_client) = UnixStream::pair().unwrap();
        missing_client.write_all(&[1]).unwrap();
        let missing = super::receive_one_shot_broker_stream(&missing_server).unwrap_err();

        let (extra_server, extra_client) = UnixStream::pair().unwrap();
        let (first, _first_peer) = UnixStream::pair().unwrap();
        let (second, _second_peer) = UnixStream::pair().unwrap();
        send_test_descriptors(&extra_client, &[first.as_raw_fd(), second.as_raw_fd()]);
        let extra = super::receive_one_shot_broker_stream(&extra_server).unwrap_err();

        let (file_server, file_client) = UnixStream::pair().unwrap();
        let file = tempfile::tempfile().unwrap();
        send_test_descriptors(&file_client, &[file.as_raw_fd()]);
        let non_socket = super::receive_one_shot_broker_stream(&file_server).unwrap_err();

        assert!(missing.contains("exactly one"));
        assert!(extra.contains("exactly one"));
        assert!(non_socket.contains("not a stream socket"));
    }

    #[test]
    fn broker_control_handoff_rejects_direct_frames_and_unconnected_sockets() {
        let (direct_server, mut direct_client) = UnixStream::pair().unwrap();
        direct_client.write_all(b"{").unwrap();
        let direct = super::receive_one_shot_broker_stream(&direct_server).unwrap_err();

        let descriptor = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        assert!(descriptor >= 0);
        let unconnected_socket = unsafe { UnixStream::from_raw_fd(descriptor) };
        let (listener_server, listener_client) = UnixStream::pair().unwrap();
        send_test_descriptors(&listener_client, &[unconnected_socket.as_raw_fd()]);
        let unconnected = super::receive_one_shot_broker_stream(&listener_server).unwrap_err();

        assert!(direct.contains("direct request protocol is forbidden"));
        assert!(unconnected.contains("not a connected response channel"));
    }

    #[test]
    fn broker_control_handoff_requires_ack_and_remains_one_shot() {
        let (mut control_server, control_client) = UnixStream::pair().unwrap();
        let (broker_response, _agent_response) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _response = super::receive_one_shot_broker_stream(&control_server).unwrap();
            let mut frame = String::new();
            BufReader::new(&mut control_server)
                .read_line(&mut frame)
                .unwrap();
            VcsBrokerRequest::from_json(serde_json::from_str(&frame).unwrap()).unwrap();
            super::write_broker_control_ack(&mut control_server).unwrap();
        });
        let mut client = VcsBrokerClient {
            control_stream: control_client,
            response_stream: None,
            request_handed_off: false,
            verified_server: verified_test_peer(),
        };
        let request = VcsBrokerRequest::from_json(request_json()).unwrap();

        client.handoff_request(&request, &broker_response).unwrap();
        let replay = client
            .handoff_request(&request, &broker_response)
            .unwrap_err();

        assert!(replay.contains("one-shot"));
        server.join().unwrap();
    }

    fn broker_vault_fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for child in [
            "repositories",
            "staging",
            "published",
            "rewinds",
            "executables",
        ] {
            let path = root.path().join(child);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        root
    }

    fn broker_operator_fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    #[test]
    fn rewind_artifacts_are_broker_owned_and_stage_with_exact_digest() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let envelope = authorized_envelope();
        let workspace = vault.private_workspace_paths(&envelope).unwrap();
        std::fs::create_dir(&workspace.published_root).unwrap();
        std::fs::set_permissions(
            &workspace.published_root,
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(
            workspace.published_root.join("phase.txt"),
            "before execute\n",
        )
        .unwrap();
        let snapshot_id = Uuid::new_v4();

        let receipt = vault
            .checkpoint_rewind_artifact(&envelope, snapshot_id)
            .unwrap();
        assert_eq!(receipt.snapshot_id(), snapshot_id);
        assert_eq!(
            receipt.artifact_key(),
            format!("rewind-{}", snapshot_id.simple())
        );
        assert!(vault.rewinds_root().join(receipt.artifact_key()).is_dir());

        std::fs::write(
            workspace.published_root.join("phase.txt"),
            "failed execute\n",
        )
        .unwrap();
        let staged = vault
            .stage_rewind_artifact(&envelope, snapshot_id, receipt.content_digest())
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(staged.worktree_root().join("phase.txt")).unwrap(),
            "before execute\n"
        );
        assert_eq!(
            super::digest_broker_content_root(staged.worktree_root()).unwrap(),
            receipt.content_digest()
        );
    }

    #[test]
    fn rewind_artifact_digest_tampering_fails_before_restore_staging() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let envelope = authorized_envelope();
        let workspace = vault.private_workspace_paths(&envelope).unwrap();
        std::fs::create_dir(&workspace.published_root).unwrap();
        std::fs::set_permissions(
            &workspace.published_root,
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(workspace.published_root.join("phase.txt"), "trusted\n").unwrap();
        let snapshot_id = Uuid::new_v4();
        let receipt = vault
            .checkpoint_rewind_artifact(&envelope, snapshot_id)
            .unwrap();
        std::fs::write(
            vault
                .rewinds_root()
                .join(receipt.artifact_key())
                .join("phase.txt"),
            "tampered\n",
        )
        .unwrap();

        let error = vault
            .stage_rewind_artifact(&envelope, snapshot_id, receipt.content_digest())
            .unwrap_err();
        assert!(error.contains("does not match its ledger proof"));
        assert!(!workspace.stage_root.exists());
    }

    fn authorized_envelope() -> super::AuthorizedVcsBrokerEnvelope {
        let request = VcsBrokerRequest::from_json(request_json()).unwrap();
        let request_id = request.request_id;
        super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization: super::AuthorizedVcsBrokerRequest {
                request_id,
                peer: verified_test_peer(),
            },
        }
    }

    fn authorized_jujutsu_envelope() -> super::AuthorizedVcsBrokerEnvelope {
        let mut value = request_json();
        value["authorization"]["backend"] = json!("jujutsu");
        let request = VcsBrokerRequest::from_json(value).unwrap();
        let request_id = request.request_id;
        super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization: super::AuthorizedVcsBrokerRequest {
                request_id,
                peer: verified_test_peer(),
            },
        }
    }

    fn authorized_envelope_with_request_id(request_id: Uuid) -> super::AuthorizedVcsBrokerEnvelope {
        let mut value = request_json();
        value["request_id"] = json!(request_id.to_string());
        let request = VcsBrokerRequest::from_json(value).unwrap();
        super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization: super::AuthorizedVcsBrokerRequest {
                request_id,
                peer: verified_test_peer(),
            },
        }
    }

    #[test]
    fn broker_vault_requires_exact_owner_mode_and_real_private_children() {
        let valid = broker_vault_fixture();
        let identity = std::fs::metadata(valid.path()).unwrap();
        VcsBrokerVault::open(valid.path(), identity.uid(), identity.gid()).unwrap();

        let broad = broker_vault_fixture();
        std::fs::set_permissions(broad.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = VcsBrokerVault::open(broad.path(), identity.uid(), identity.gid()).unwrap_err();
        assert!(error.contains("mode 0700"));

        let linked = broker_vault_fixture();
        std::fs::remove_dir(linked.path().join("staging")).unwrap();
        symlink("/tmp", linked.path().join("staging")).unwrap();
        let error =
            VcsBrokerVault::open(linked.path(), identity.uid(), identity.gid()).unwrap_err();
        assert!(error.contains("non-symlink directory"));
    }

    #[test]
    fn broker_daemon_config_rejects_group_or_world_readable_file() {
        let directory = broker_operator_fixture();
        let config_path = directory.path().join("broker.json");
        std::fs::write(&config_path, "{}\n").unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let identity = std::fs::metadata(directory.path()).unwrap();

        let error =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .err()
                .unwrap();

        assert!(error.contains("mode 0600"));
    }

    #[test]
    fn broker_daemon_config_rejects_a_group_writable_parent() {
        let operator = broker_operator_fixture();
        let identity = std::fs::metadata(operator.path()).unwrap();
        std::fs::set_permissions(operator.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
        let config_path = operator.path().join("broker.json");
        std::fs::write(&config_path, b"{}").unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap_err();

        assert!(error.contains("config parent must have mode 0700"));
    }

    #[test]
    fn broker_daemon_config_rejects_symlinked_file() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let target_path = directory.path().join("broker-target.json");
        let config_path = directory.path().join("broker.json");
        std::fs::write(&target_path, "{}\n").unwrap();
        std::fs::set_permissions(&target_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target_path, &config_path).unwrap();

        let error =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .err()
                .unwrap();

        assert!(error.contains("non-symlink regular file"));
    }

    #[test]
    fn broker_daemon_config_loads_a_complete_operator_schema() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let config_path = directory.path().join("broker.json");
        let executable = directory.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let digest = file_sha256(&executable);
        let vault = directory.path().join("vault");
        let socket = directory.path().join("run/broker.sock");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault,
            "socket_path": socket,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": digest
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();

        assert_eq!(
            config.vault_root(),
            value["vault_root"].as_str().map(Path::new).unwrap()
        );
        assert_eq!(
            config.socket_path(),
            value["socket_path"].as_str().map(Path::new).unwrap()
        );
        assert_eq!(config.broker_uid(), identity.uid());
        assert_eq!(config.broker_gid(), identity.gid());
        assert_eq!(config.authorized_peer_uid(), identity.uid());
        assert_eq!(config.authorized_peer_gid(), identity.gid());
        assert_eq!(
            config.git_source(),
            value["git"]["source"].as_str().map(Path::new).unwrap()
        );
        assert_eq!(
            config.git_digest(),
            value["git"]["sha256"].as_str().unwrap()
        );
        assert!(config.jujutsu().is_none());
    }

    #[test]
    fn broker_daemon_config_rejects_unknown_top_level_authority() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let config_path = directory.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": directory.path().join("vault"),
            "socket_path": directory.path().join("run/broker.sock"),
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": directory.path().join("approved-git"),
                "sha256": "a".repeat(64)
            },
            "jujutsu": null,
            "database_url": "postgres://attacker-controlled"
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .err()
                .unwrap();

        assert!(error.contains("schema is invalid"));
        assert!(error.contains("unknown field"));
    }

    #[test]
    fn broker_daemon_config_rejects_unknown_executable_authority() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let config_path = directory.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": directory.path().join("vault"),
            "socket_path": directory.path().join("run/broker.sock"),
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": directory.path().join("approved-git"),
                "sha256": "a".repeat(64),
                "arguments": ["--upload-pack=/attacker-controlled"]
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .err()
                .unwrap();

        assert!(error.contains("schema is invalid"));
        assert!(error.contains("unknown field"));
    }

    #[test]
    fn broker_daemon_config_rejects_malformed_authority_values() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let config_path = directory.path().join("broker.json");
        let valid = json!({
            "protocol_version": 2,
            "vault_root": directory.path().join("vault"),
            "socket_path": directory.path().join("run/broker.sock"),
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": directory.path().join("approved-git"),
                "sha256": "a".repeat(64)
            },
            "jujutsu": null
        });
        let mut unsupported_version = valid.clone();
        unsupported_version["protocol_version"] = json!(1);
        let mut relative_vault = valid.clone();
        relative_vault["vault_root"] = json!("relative/vault");
        let mut shared_authority_path = valid.clone();
        shared_authority_path["socket_path"] = shared_authority_path["vault_root"].clone();
        let mut wrong_service_identity = valid.clone();
        wrong_service_identity["broker_uid"] = json!(identity.uid().wrapping_add(1));
        let mut relative_executable = valid.clone();
        relative_executable["git"]["source"] = json!("bin/git");
        let mut uppercase_digest = valid;
        uppercase_digest["git"]["sha256"] = json!("A".repeat(64));

        for (case, value) in [
            ("unsupported protocol", unsupported_version),
            ("relative vault", relative_vault),
            ("shared authority path", shared_authority_path),
            ("wrong service identity", wrong_service_identity),
            ("relative executable", relative_executable),
            ("uppercase digest", uppercase_digest),
        ] {
            std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
            std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let result =
                super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid());
            assert!(
                result.is_err(),
                "malformed config case was accepted: {case}"
            );
        }
    }

    #[test]
    fn broker_daemon_config_rejects_aba_replacement_while_parsing() {
        let directory = broker_operator_fixture();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let config_path = directory.path().join("broker.json");
        let displaced_path = directory.path().join("broker.original");
        let value = json!({
            "protocol_version": 2,
            "vault_root": directory.path().join("vault"),
            "socket_path": directory.path().join("run/broker.sock"),
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": directory.path().join("approved-git"),
                "sha256": "a".repeat(64)
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error = super::VcsBrokerDaemonConfig::load_with_parse_hook(
            &config_path,
            identity.uid(),
            identity.gid(),
            || {
                std::fs::rename(&config_path, &displaced_path).unwrap();
                std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
                std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
                std::fs::remove_file(&config_path).unwrap();
                std::fs::rename(&displaced_path, &config_path).unwrap();
            },
        )
        .err()
        .unwrap();

        assert!(error.contains("changed while parsing"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn broker_daemon_config_builds_the_complete_trusted_runtime() {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let digest = file_sha256(&executable);
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": digest
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();

        let daemon = config.build_runtime().unwrap();

        assert_eq!(daemon.provisioner.git.digest(), digest);
        assert!(daemon.provisioner.jujutsu.is_none());
        assert_eq!(
            daemon.server.peer_policy,
            VcsBrokerPeerPolicy::new(identity.uid(), identity.gid()).unwrap()
        );
        let socket_metadata =
            std::fs::symlink_metadata(value["socket_path"].as_str().unwrap()).unwrap();
        assert!(socket_metadata.file_type().is_socket());
        assert_eq!(socket_metadata.mode() & 0o7777, 0o660);
    }

    #[test]
    fn broker_restart_reopens_the_existing_verified_executable_slot() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let source_directory = tempfile::tempdir().unwrap();
        let executable = source_directory.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let digest = file_sha256(&executable);
        let first = vault
            .pin_executable(super::VcsBrokerExecutableKind::Git, &executable, &digest)
            .unwrap();
        let first_identity = std::fs::metadata(first.path()).unwrap();
        drop(first);
        std::fs::remove_file(&executable).unwrap();

        let reopened = vault
            .open_or_pin_executable(super::VcsBrokerExecutableKind::Git, &executable, &digest)
            .unwrap();

        let reopened_identity = std::fs::metadata(reopened.path()).unwrap();
        assert_eq!(reopened_identity.dev(), first_identity.dev());
        assert_eq!(reopened_identity.ino(), first_identity.ino());
        assert_eq!(reopened.digest(), digest);
        reopened.verify().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn broker_daemon_restart_reuses_verified_slots_without_external_sources() {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let digest = file_sha256(&executable);
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": digest
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let first_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let first_runtime = first_config.build_runtime().unwrap();
        let first_pinned_identity =
            std::fs::metadata(first_runtime.provisioner.git.path()).unwrap();
        drop(first_runtime);
        std::fs::remove_file(&socket_path).unwrap();
        std::fs::remove_file(&executable).unwrap();

        let restart_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let restarted = restart_config.build_runtime().unwrap();

        let restarted_identity = std::fs::metadata(restarted.provisioner.git.path()).unwrap();
        assert_eq!(restarted_identity.dev(), first_pinned_identity.dev());
        assert_eq!(restarted_identity.ino(), first_pinned_identity.ino());
        assert_eq!(restarted.provisioner.git.digest(), digest);
        restarted.provisioner.git.verify().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn broker_daemon_restart_replaces_a_proven_stale_socket() {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": file_sha256(&executable)
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let first_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let first_runtime = first_config.build_runtime().unwrap();
        let stale_identity = std::fs::symlink_metadata(&socket_path).unwrap();
        drop(first_runtime);

        let restart_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let restarted = restart_config.build_runtime().unwrap();

        let rebound_identity = std::fs::symlink_metadata(&socket_path).unwrap();
        assert!(rebound_identity.file_type().is_socket());
        assert_ne!(rebound_identity.ino(), stale_identity.ino());
        let client =
            VcsBrokerClient::connect(&socket_path, identity.uid(), identity.gid()).unwrap();
        assert_eq!(client.verified_server().uid(), identity.uid());
        drop(client);
        drop(restarted);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn broker_daemon_restart_preserves_an_active_socket() {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": file_sha256(&executable)
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let first_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let first_runtime = first_config.build_runtime().unwrap();
        let active_identity = std::fs::symlink_metadata(&socket_path).unwrap();
        let restart_config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();

        let error = restart_config.build_runtime().err().unwrap();

        let preserved = std::fs::symlink_metadata(&socket_path).unwrap();
        assert!(error.contains("active broker socket"));
        assert_eq!(preserved.dev(), active_identity.dev());
        assert_eq!(preserved.ino(), active_identity.ino());
        drop(first_runtime);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_daemon_continues_after_a_malformed_connection(pool: PgPool) {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": file_sha256(&executable)
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let runtime = config.build_runtime().unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let serve = tokio::spawn(async move {
            runtime
                .serve_until(&pool, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        let mut slow_client = UnixStream::connect(&socket_path).unwrap();
        slow_client.write_all(b"{").unwrap();
        for _ in 0..2 {
            let client_path = socket_path.clone();
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                tokio::task::spawn_blocking(move || {
                    let mut client = UnixStream::connect(client_path).unwrap();
                    client.write_all(b"{not-json}\n").unwrap();
                    client.shutdown(std::net::Shutdown::Write).unwrap();
                    let mut response = Vec::new();
                    client.read_to_end(&mut response).unwrap();
                    assert!(response.is_empty());
                }),
            )
            .await
            .expect("a slow authorized peer must not starve later connections")
            .unwrap();
        }
        drop(slow_client);
        shutdown_tx.send(()).unwrap();

        let report = serve.await.unwrap().unwrap();
        assert_eq!(report.accepted_connections(), 3);
        assert_eq!(report.completed_connections(), 0);
        assert_eq!(report.failed_connections(), 3);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn broker_daemon_shutdown_drains_an_already_accepted_connection() {
        let operator = broker_operator_fixture();
        let vault_directory = broker_vault_fixture();
        let identity = std::fs::metadata(vault_directory.path()).unwrap();
        let executable = operator.path().join("approved-git");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_parent = operator.path().join("run");
        std::fs::create_dir(&socket_parent).unwrap();
        std::fs::set_permissions(&socket_parent, std::fs::Permissions::from_mode(0o710)).unwrap();
        let socket_path = socket_parent.join("broker.sock");
        let config_path = operator.path().join("broker.json");
        let value = json!({
            "protocol_version": 2,
            "vault_root": vault_directory.path(),
            "socket_path": socket_path,
            "broker_uid": identity.uid(),
            "broker_gid": identity.gid(),
            "authorized_peer_uid": identity.uid(),
            "authorized_peer_gid": identity.gid(),
            "git": {
                "source": executable,
                "sha256": file_sha256(&executable)
            },
            "jujutsu": null
        });
        std::fs::write(&config_path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let config =
            super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
                .unwrap();
        let runtime = config.build_runtime().unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .unwrap();
        let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel::<()>();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let serve = tokio::spawn(async move {
            let mut accepted_tx = Some(accepted_tx);
            runtime
                .serve_until_with_admission_hook(
                    &pool,
                    async {
                        let _ = shutdown_rx.await;
                    },
                    || {
                        if let Some(sender) = accepted_tx.take() {
                            let _ = sender.send(());
                        }
                    },
                )
                .await
        });
        let client_path = socket_path.clone();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let client = tokio::task::spawn_blocking(move || {
            let mut control = UnixStream::connect(client_path).unwrap();
            let (broker_response, mut agent_response) = UnixStream::pair().unwrap();
            super::send_one_shot_broker_stream(&control, &broker_response).unwrap();
            drop(broker_response);
            control.write_all(b"{not-json").unwrap();
            finish_rx.recv().unwrap();
            control.write_all(b"}\n").unwrap();
            control.shutdown(std::net::Shutdown::Write).unwrap();
            let mut response = Vec::new();
            agent_response.read_to_end(&mut response).unwrap();
            response
        });

        accepted_rx.await.unwrap();
        shutdown_tx.send(()).unwrap();
        finish_tx.send(()).unwrap();

        assert!(client.await.unwrap().is_empty());
        let report = serve.await.unwrap().unwrap();
        assert_eq!(report.accepted_connections(), 1);
        assert_eq!(report.completed_connections(), 0);
        assert_eq!(report.failed_connections(), 1);
    }

    #[test]
    fn broker_prepares_private_workspace_from_authorized_ids_only() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();

        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        assert_eq!(workspace.stage_root().parent(), Some(vault.staging_root()));
        assert_eq!(
            workspace.repository_root().parent(),
            Some(vault.repositories_root())
        );
        assert_eq!(
            workspace.published_root().parent(),
            Some(vault.published_root())
        );
        for private in [
            workspace.stage_root(),
            workspace.metadata_root(),
            workspace.worktree_root(),
        ] {
            let metadata = std::fs::symlink_metadata(private).unwrap();
            assert!(metadata.is_dir());
            assert!(!metadata.file_type().is_symlink());
            assert_eq!(metadata.mode() & 0o7777, 0o700);
            assert_eq!(metadata.uid(), identity.uid());
            assert_eq!(metadata.gid(), identity.gid());
        }
    }

    #[test]
    fn broker_refuses_to_reuse_a_preexisting_stage_entry() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let envelope = authorized_envelope();
        let occupied = vault
            .staging_root()
            .join(format!("stage-{}", envelope.authorization().request_id()));
        symlink("/tmp", &occupied).unwrap();

        let error = vault.prepare_private_workspace(&envelope).unwrap_err();

        assert!(error.contains("staging entry already exists"));
        assert!(std::fs::symlink_metadata(occupied)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn broker_fails_closed_when_the_staging_quota_is_exhausted() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        for index in 0..super::VCS_BROKER_MAX_STAGING_ENTRIES {
            super::create_private_broker_directory(
                &vault.staging_root().join(format!("occupied-{index}")),
                identity.uid(),
                identity.gid(),
                "quota fixture",
            )
            .unwrap();
        }

        let error = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap_err();

        assert!(error.contains("staging quota is exhausted"));
    }

    #[test]
    fn broker_publishes_a_complete_content_root_atomically() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        std::fs::create_dir(workspace.worktree_root().join("src")).unwrap();
        std::fs::write(
            workspace.worktree_root().join("src/lib.rs"),
            "pub fn broker_owned() {}\n",
        )
        .unwrap();

        let snapshot = super::verified_git_snapshot_for_test(&"b".repeat(40));
        let receipt = vault
            .publish_content_verified(&workspace, &snapshot)
            .unwrap();
        let published = receipt.published_root();

        assert_eq!(published, workspace.published_root());
        assert_eq!(
            std::fs::read_to_string(published.join("src/lib.rs")).unwrap(),
            "pub fn broker_owned() {}\n"
        );
        assert!(!vault
            .published_root()
            .join(format!(".publish-{}", workspace.request_id()))
            .exists());
        assert_eq!(receipt.vcs_commit_id(), "b".repeat(40));
        assert_eq!(receipt.vcs_change_id(), None);
        assert_eq!(receipt.content_digest().len(), 64);
    }

    #[test]
    fn broker_atomically_replaces_a_publication_and_retains_the_predecessor() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(Uuid::new_v4()))
            .unwrap();
        std::fs::write(first.worktree_root().join("version.txt"), "first\n").unwrap();
        let published = vault.publish_content(&first).unwrap();
        let predecessor_identity = std::fs::symlink_metadata(&published).unwrap();
        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();
        std::fs::write(second.worktree_root().join("version.txt"), "second\n").unwrap();

        let snapshot = super::verified_git_snapshot_for_test(&"a".repeat(40));
        let receipt = vault
            .publish_successor_content_verified(&second, &snapshot)
            .unwrap();

        assert_eq!(receipt.published_root(), published);
        assert_eq!(
            std::fs::read_to_string(receipt.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(receipt.retired_root().join("version.txt")).unwrap(),
            "first\n"
        );
        assert_eq!(
            receipt.retired_root(),
            vault
                .published_root()
                .join(format!(".retired-{second_request}"))
        );
        let retired_identity = std::fs::symlink_metadata(receipt.retired_root()).unwrap();
        assert_eq!(retired_identity.dev(), predecessor_identity.dev());
        assert_eq!(retired_identity.ino(), predecessor_identity.ino());
        assert_ne!(receipt.published_inode(), receipt.retired_inode());
        assert_eq!(receipt.vcs_commit_id(), "a".repeat(40));
        assert_eq!(receipt.vcs_change_id(), None);
        assert_eq!(receipt.content_digest().len(), 64);
        assert!(receipt
            .content_digest()
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn broker_preopened_old_root_descriptor_cannot_reach_the_successor_root() {
        // Adversarial matrix row: a descriptor pre-opened on the currently
        // published file, then a successor published over that path. macOS
        // RENAME_SWAP rebinds the path to the new inode while the pre-opened
        // descriptor stays bound to the retired inode, so it can neither read
        // nor mutate the successor root. This proves the UID-independent vnode
        // semantics in-process (the fixture is single-process, owned by the
        // broker UID); the *cross-UID* guarantee — that a real agent-UID process
        // cannot pre-open anything beneath the 0700 broker-owned published root
        // at all — rests additionally on directory permissions and is proven by
        // the installed adversarial harness (preopened_source_fd=true).
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(Uuid::new_v4()))
            .unwrap();
        std::fs::write(first.worktree_root().join("version.txt"), "first\n").unwrap();
        let published = vault.publish_content(&first).unwrap();

        // The attacker holds a writable descriptor on the live published file
        // before the successor swap.
        let mut preopened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(published.join("version.txt"))
            .unwrap();

        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();
        std::fs::write(second.worktree_root().join("version.txt"), "second\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"a".repeat(40));
        let receipt = vault
            .publish_successor_content_verified(&second, &snapshot)
            .unwrap();

        // The live published root now serves the successor content.
        assert_eq!(receipt.published_root(), published);
        assert_eq!(
            std::fs::read_to_string(published.join("version.txt")).unwrap(),
            "second\n"
        );
        // The pre-opened descriptor still observes the retired inode, not the
        // successor content that now occupies the path.
        let mut observed = String::new();
        preopened.seek(std::io::SeekFrom::Start(0)).unwrap();
        preopened.read_to_string(&mut observed).unwrap();
        assert_eq!(observed, "first\n");

        // A write through the pre-opened descriptor lands on the retired inode
        // and cannot corrupt the live published root.
        preopened.seek(std::io::SeekFrom::Start(0)).unwrap();
        preopened.write_all(b"attac").unwrap();
        preopened.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(published.join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(receipt.retired_root().join("version.txt")).unwrap(),
            "attac\n"
        );
    }

    #[test]
    fn broker_reconciles_a_crash_immediately_after_successor_swap() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(Uuid::new_v4()))
            .unwrap();
        std::fs::write(first.worktree_root().join("version.txt"), "first\n").unwrap();
        vault.publish_content(&first).unwrap();
        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();
        std::fs::write(second.worktree_root().join("version.txt"), "second\n").unwrap();

        let error = vault
            .publish_successor_content_with_fault(
                &second,
                super::VcsBrokerPublicationFault::AfterSwap,
            )
            .unwrap_err();

        assert!(error.contains("injected post-swap crash"));
        assert_eq!(
            std::fs::read_to_string(second.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(
                vault
                    .published_root()
                    .join(format!(".publish-{second_request}/version.txt"))
            )
            .unwrap(),
            "first\n"
        );

        let receipt = vault.reconcile_successor_publication(&second).unwrap();

        assert_eq!(
            std::fs::read_to_string(receipt.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(receipt.retired_root().join("version.txt")).unwrap(),
            "first\n"
        );
        assert!(second
            .metadata_root()
            .join("publication-intent.json")
            .is_file());
    }

    #[test]
    fn broker_reconciles_a_crash_after_successor_prepare_before_swap() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(Uuid::new_v4()))
            .unwrap();
        std::fs::write(first.worktree_root().join("version.txt"), "first\n").unwrap();
        vault.publish_content(&first).unwrap();
        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();
        std::fs::write(second.worktree_root().join("version.txt"), "second\n").unwrap();

        let error = vault
            .publish_successor_content_with_fault(
                &second,
                super::VcsBrokerPublicationFault::BeforeSwap,
            )
            .unwrap_err();

        assert!(error.contains("injected pre-swap crash"));
        assert_eq!(
            std::fs::read_to_string(second.published_root().join("version.txt")).unwrap(),
            "first\n"
        );
        let receipt = vault.reconcile_successor_publication(&second).unwrap();
        assert_eq!(
            std::fs::read_to_string(receipt.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(receipt.retired_root().join("version.txt")).unwrap(),
            "first\n"
        );
    }

    #[test]
    fn broker_publication_rejects_vcs_metadata() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        std::fs::create_dir(workspace.worktree_root().join(".git")).unwrap();

        let error = vault.publish_content(&workspace).unwrap_err();

        assert!(error.contains("VCS metadata"));
        assert!(!workspace.published_root().exists());
    }

    #[test]
    fn broker_publication_preserves_a_contained_relative_symlink() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        std::fs::write(workspace.worktree_root().join("target.txt"), "trusted\n").unwrap();
        symlink("target.txt", workspace.worktree_root().join("link.txt")).unwrap();

        let published = vault.publish_content(&workspace).unwrap();

        assert_eq!(
            std::fs::read_link(published.join("link.txt")).unwrap(),
            PathBuf::from("target.txt")
        );
    }

    #[test]
    fn broker_publication_rejects_an_escaping_symlink() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        symlink("../metadata", workspace.worktree_root().join("escape")).unwrap();

        let error = vault.publish_content(&workspace).unwrap_err();

        assert!(error.contains("symlink escapes"));
        assert!(!workspace.published_root().exists());
    }

    async fn issued_request(pool: &PgPool, marker: &str) -> serde_json::Value {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Broker authorization', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let repository =
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id);
        let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            task_id,
            run_id,
            "broker-agent",
            3,
        )
        .unwrap();
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,'broker-agent',3,'git',$6,
               now() + interval '1 hour')"#,
        )
        .bind("a".repeat(64))
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(workspace.slug())
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();

        json!({
            "protocol_version": 2,
            "request_id": Uuid::new_v4(),
            "authorization": {
                "capability_hash": "a".repeat(64),
                "company_id": company_id,
                "repository_id": repository_id,
                "repository_generation": 7,
                "task_id": task_id,
                "run_id": run_id,
                "agent_id": "broker-agent",
                "workspace_generation": 3,
                "backend": "git"
            },
            "operation": { "kind": "provision_workspace" }
        })
    }

    async fn issued_request_for_source(
        pool: &PgPool,
        marker: &str,
        source: &Path,
    ) -> serde_json::Value {
        issued_request_for_source_backend(pool, marker, source, VcsBackendKind::Git).await
    }

    async fn issued_request_for_source_backend(
        pool: &PgPool,
        marker: &str,
        source: &Path,
        backend: VcsBackendKind,
    ) -> serde_json::Value {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Broker provisioning', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let repository =
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id);
        let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            task_id,
            run_id,
            "broker-agent",
            3,
        )
        .unwrap();
        let canonical = source.canonicalize().unwrap();
        let metadata = std::fs::symlink_metadata(&canonical).unwrap();
        let source_content_digest = super::digest_registered_repository_source(&canonical).unwrap();
        let backend_name = match backend {
            VcsBackendKind::Git => "git",
            VcsBackendKind::Jujutsu => "jujutsu",
        };
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,$4,$5,$6,7,$7)")
            .bind(company_id)
            .bind(repository_id)
            .bind(canonical.to_string_lossy().as_ref())
            .bind(backend_name)
            .bind(i64::try_from(metadata.dev()).unwrap())
            .bind(i64::try_from(metadata.ino()).unwrap())
            .bind(source_content_digest)
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,'broker-agent',3,$6,$7,
               now() + interval '1 hour')"#,
        )
        .bind("a".repeat(64))
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(backend_name)
        .bind(workspace.slug())
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();

        json!({
            "protocol_version": 2,
            "request_id": Uuid::new_v4(),
            "authorization": {
                "capability_hash": "a".repeat(64),
                "company_id": company_id,
                "repository_id": repository_id,
                "repository_generation": 7,
                "task_id": task_id,
                "run_id": run_id,
                "agent_id": "broker-agent",
                "workspace_generation": 3,
                "backend": backend_name
            },
            "operation": { "kind": "provision_workspace" }
        })
    }

    fn verified_test_peer() -> super::VerifiedVcsBrokerPeer {
        let (server, _client) = UnixStream::pair().unwrap();
        let process = std::fs::metadata(".").unwrap();
        let policy = VcsBrokerPeerPolicy::new(process.uid(), process.gid()).unwrap();
        verify_broker_peer(&server, &policy).unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_authorizes_an_exact_active_capability(pool: PgPool) {
        let request =
            VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-capability-valid").await)
                .unwrap();

        let authorized = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();

        assert_eq!(authorized.request_id(), request.request_id);
        assert_eq!(authorized.peer().uid(), verified_test_peer().uid());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_prepare_is_capability_scoped_and_durable(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-prepare").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let digest = "d".repeat(64);

        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &digest,
            42,
            101,
            Some((42, 100)),
        )
        .await
        .unwrap();

        let row = sqlx::query_as::<_, (String, String, String, i64, Option<i64>)>(
            r#"SELECT state, content_digest, vcs_commit_id,
                      successor_inode, predecessor_inode
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "prepared");
        assert_eq!(row.1, digest);
        assert_eq!(row.2, "c".repeat(40));
        assert_eq!(row.3, 101);
        assert_eq!(row.4, Some(100));
        let event_count = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2 AND kind='prepared'"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_recovery_holds_one_lock_and_lists_only_immutable_proof(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-startup-recovery-list").await,
        )
        .unwrap();
        let company_id = request.authorization().company_id;
        let request_id = request.request_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let digest = "d".repeat(64);
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &digest,
            42,
            101,
            Some((42, 100)),
        )
        .await
        .unwrap();

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let competing = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap_err();
        let rows = recovery.load_batch(10).await.unwrap();

        assert!(competing.contains("already active"));
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.company_id(), company_id);
        assert_eq!(row.request_id(), request_id);
        assert_eq!(row.state(), "prepared");
        assert_eq!(row.content_digest(), digest);
        assert_eq!(row.vcs_commit_id(), "c".repeat(40));
        assert_eq!(row.successor_identity(), (42, 101));
        assert_eq!(row.predecessor_identity(), Some((42, 100)));
        assert!(!format!("{row:?}").contains(&"a".repeat(64)));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_recovers_initial_crash_after_prepare_before_promotion(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-initial-prepared").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(
            workspace.worktree_root().join("version.txt"),
            "recover-me\n",
        )
        .unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_initial_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            None,
        )
        .await
        .unwrap();
        drop(prepared);

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        assert_eq!(
            std::fs::read_to_string(workspace.published_root().join("version.txt")).unwrap(),
            "recover-me\n"
        );
        let state = sqlx::query_scalar::<_, String>(
            "SELECT state FROM company_vcs_broker_publications WHERE company_id=$1 AND request_id=$2",
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_recovers_successor_crash_after_prepare_before_swap(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-successor-prepared").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::create_dir(workspace.published_root()).unwrap();
        std::fs::set_permissions(
            workspace.published_root(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(workspace.published_root().join("version.txt"), "first\n").unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "second\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_successor_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            Some((prepared.predecessor_device, prepared.predecessor_inode)),
        )
        .await
        .unwrap();
        drop(prepared);

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        assert_eq!(
            std::fs::read_to_string(workspace.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(
                vault
                    .published_root()
                    .join(format!(".retired-{}", workspace.request_id()))
                    .join("version.txt")
            )
            .unwrap(),
            "first\n"
        );
        let state = sqlx::query_scalar::<_, String>(
            "SELECT state FROM company_vcs_broker_publications WHERE company_id=$1 AND request_id=$2",
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_recovers_successor_crash_after_swap_before_ledger_publish(
        pool: PgPool,
    ) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-successor-swapped").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::create_dir(workspace.published_root()).unwrap();
        std::fs::set_permissions(
            workspace.published_root(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(workspace.published_root().join("version.txt"), "first\n").unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "second\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_successor_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            Some((prepared.predecessor_device, prepared.predecessor_inode)),
        )
        .await
        .unwrap();
        let error = vault
            .promote_prepared_successor(
                &workspace,
                prepared,
                super::VcsBrokerPublicationFault::AfterSwap,
            )
            .unwrap_err();
        assert!(error.contains("post-swap crash"));

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        assert_eq!(
            std::fs::read_to_string(workspace.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(
                vault
                    .published_root()
                    .join(format!(".retired-{}", workspace.request_id()))
                    .join("version.txt")
            )
            .unwrap(),
            "first\n"
        );
        let state = sqlx::query_scalar::<_, String>(
            "SELECT state FROM company_vcs_broker_publications WHERE company_id=$1 AND request_id=$2",
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_resolves_unverified_published_commit_from_exact_filesystem_proof(
        pool: PgPool,
    ) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-unverified-published").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "durable\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_initial_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            None,
        )
        .await
        .unwrap();
        vault
            .promote_prepared_initial(&workspace, prepared)
            .unwrap();
        super::record_broker_publication_published_with_fault(
            &pool,
            &envelope,
            super::VcsBrokerLedgerFault::CommitFailureBeforeDurability,
        )
        .await
        .unwrap_err();

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        let row = sqlx::query_as::<_, (String, i64, i64)>(
            r#"SELECT state,
                      count(*) FILTER (WHERE kind='published'),
                      count(*) FILTER (WHERE kind='completed')
                 FROM company_vcs_broker_publications p
                 JOIN company_vcs_broker_publication_events e
                   USING (company_id, request_id)
                WHERE p.company_id=$1 AND p.request_id=$2
                GROUP BY state"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row, ("completed".to_string(), 1, 1));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_completes_a_proven_published_ledger_row(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-published-row").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "published\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_initial_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            None,
        )
        .await
        .unwrap();
        vault
            .promote_prepared_initial(&workspace, prepared)
            .unwrap();
        super::record_broker_publication_published(&pool, &envelope)
            .await
            .unwrap();

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        let state = sqlx::query_scalar::<_, String>(
            "SELECT state FROM company_vcs_broker_publications WHERE company_id=$1 AND request_id=$2",
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_marks_tampered_prepared_content_for_reconciliation(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-tampered-prepared").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "trusted\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_initial_content(&workspace, &snapshot)
            .unwrap();
        let prepared_root = prepared.prepared_root.clone();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            None,
        )
        .await
        .unwrap();
        drop(prepared);
        std::fs::write(prepared_root.join("attacker.txt"), "drift\n").unwrap();

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 0);
        assert_eq!(report.reconciliation_required(), 1);
        assert!(!workspace.published_root().exists());
        let row = sqlx::query_as::<_, (String, Option<String>, i64)>(
            r#"SELECT p.state, p.last_error_class,
                      count(*) FILTER (WHERE e.kind='reconciliation_required')
                 FROM company_vcs_broker_publications p
                 JOIN company_vcs_broker_publication_events e
                   USING (company_id, request_id)
                WHERE p.company_id=$1 AND p.request_id=$2
                GROUP BY p.state, p.last_error_class"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "reconciliation_required".to_string(),
                Some("startup_filesystem_state_ambiguous".to_string()),
                1,
            )
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_startup_resolves_unverified_completed_commit_from_exact_filesystem_proof(
        pool: PgPool,
    ) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-recover-unverified-completed").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "durable\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        let prepared = vault
            .prepare_initial_content(&workspace, &snapshot)
            .unwrap();
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &prepared.snapshot,
            &prepared.content_digest,
            prepared.successor_device,
            prepared.successor_inode,
            None,
        )
        .await
        .unwrap();
        vault
            .promote_prepared_initial(&workspace, prepared)
            .unwrap();
        super::record_broker_publication_published(&pool, &envelope)
            .await
            .unwrap();
        super::complete_broker_publication_ledger_with_fault(
            &pool,
            &envelope,
            super::VcsBrokerLedgerFault::CommitFailureBeforeDurability,
        )
        .await
        .unwrap_err();

        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery.reconcile_all(&vault, 10).await.unwrap();

        assert_eq!(report.recovered(), 1);
        assert_eq!(report.reconciliation_required(), 0);
        let row = sqlx::query_as::<_, (String, i64, i64)>(
            r#"SELECT state,
                      count(*) FILTER (WHERE kind='published'),
                      count(*) FILTER (WHERE kind='completed')
                 FROM company_vcs_broker_publications p
                 JOIN company_vcs_broker_publication_events e
                   USING (company_id, request_id)
                WHERE p.company_id=$1 AND p.request_id=$2
                GROUP BY state"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row, ("completed".to_string(), 1, 1));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_prepare_rechecks_capability_after_authorization(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-revoked").await,
        )
        .unwrap();
        let company_id = request.authorization().company_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_workspace_admin_revoke_capability($1,$2)")
            .bind("a".repeat(64))
            .bind(company_id)
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let error = super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            None,
        )
        .await
        .unwrap_err();

        assert!(error.contains("invalid or expired"));
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM company_vcs_broker_publications WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_ledger_records_published_then_completed(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-complete").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            Some((42, 100)),
        )
        .await
        .unwrap();

        super::record_broker_publication_published(&pool, &envelope)
            .await
            .unwrap();
        super::complete_broker_publication_ledger(&pool, &envelope)
            .await
            .unwrap();

        let state = sqlx::query_scalar::<_, String>(
            r#"SELECT state FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
        let events = sqlx::query_scalar::<_, String>(
            r#"SELECT kind FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2 ORDER BY sequence"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(events, vec!["prepared", "published", "completed"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_ledger_persists_reconciliation_evidence(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-reconcile").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            Some((42, 100)),
        )
        .await
        .unwrap();

        super::mark_broker_publication_reconciliation(
            &pool,
            &envelope,
            "post_swap_identity_ambiguous",
        )
        .await
        .unwrap();

        let row = sqlx::query_as::<_, (String, Option<String>)>(
            r#"SELECT state, last_error_class
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "reconciliation_required");
        assert_eq!(row.1.as_deref(), Some("post_swap_identity_ambiguous"));
        let event = sqlx::query_as::<_, (String, Option<String>)>(
            r#"SELECT kind, error_class
                 FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2 ORDER BY sequence DESC LIMIT 1"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event.0, "reconciliation_required");
        assert_eq!(event.1.as_deref(), Some("post_swap_identity_ambiguous"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_prepare_resolves_a_lost_successful_commit(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-lost-commit").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        super::begin_broker_publication_ledger_with_fault(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            Some((42, 100)),
            super::VcsBrokerLedgerFault::LostSuccessfulCommit,
        )
        .await
        .unwrap();

        let rows = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2 AND state='prepared'"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 1);
        let events = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2 AND kind='prepared'"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_transition_resolves_a_lost_successful_commit(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-published-lost-commit").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            None,
        )
        .await
        .unwrap();

        super::record_broker_publication_published_with_fault(
            &pool,
            &envelope,
            super::VcsBrokerLedgerFault::LostSuccessfulCommit,
        )
        .await
        .unwrap();

        let state = sqlx::query_scalar::<_, String>(
            r#"SELECT state FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "published");
        let events = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2 AND kind='published'"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_transition_persists_unverified_commit_outcome(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-published-failed-commit").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));
        super::begin_broker_publication_ledger(
            &pool,
            &envelope,
            &snapshot,
            &"d".repeat(64),
            42,
            101,
            None,
        )
        .await
        .unwrap();

        let error = super::record_broker_publication_published_with_fault(
            &pool,
            &envelope,
            super::VcsBrokerLedgerFault::CommitFailureBeforeDurability,
        )
        .await
        .unwrap_err();

        assert!(error.contains("could not be verified"));
        let row = sqlx::query_as::<_, (String, Option<String>)>(
            r#"SELECT state, last_error_class
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "commit_outcome_unverified");
        assert_eq!(
            row.1.as_deref(),
            Some("published_commit_outcome_unverified")
        );
        let events = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM company_vcs_broker_publication_events
                WHERE company_id=$1 AND request_id=$2
                  AND kind='commit_outcome_unverified'"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_request_ids_are_globally_unique(pool: PgPool) {
        let definition = sqlx::query_scalar::<_, String>(
            r#"SELECT indexdef FROM pg_indexes
                WHERE schemaname='public'
                  AND indexname='uq_company_vcs_broker_publication_request_id'"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        assert!(definition.starts_with("CREATE UNIQUE INDEX"));
        assert!(definition.ends_with("USING btree (request_id)"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_publication_ledger_rejects_direct_runtime_insertion(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-publication-direct-dml").await,
        )
        .unwrap();
        let authorization = request.authorization();
        let workspace_slug = sqlx::query_scalar::<_, String>(
            "SELECT workspace_slug FROM company_vcs_workspace_capabilities WHERE company_id=$1",
        )
        .bind(authorization.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let error = sqlx::query(
            r#"INSERT INTO company_vcs_broker_publications (
                   company_id, request_id, repository_id, repository_generation,
                   task_id, run_id, agent_id, workspace_generation, workspace_slug,
                   backend, content_digest, vcs_commit_id,
                   successor_device, successor_inode
               ) VALUES ($1,$2,$3,7,$4,$5,'broker-agent',3,$6,'git',$7,$8,42,101)"#,
        )
        .bind(authorization.company_id)
        .bind(request.request_id)
        .bind(authorization.repository_id)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(workspace_slug)
        .bind("d".repeat(64))
        .bind("c".repeat(40))
        .execute(&pool)
        .await
        .unwrap_err();

        assert!(error
            .to_string()
            .contains("direct Company OS VCS ledger DML"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_governed_successor_couples_ledger_and_filesystem_boundaries(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-governed-successor").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::create_dir(workspace.published_root()).unwrap();
        std::fs::set_permissions(
            workspace.published_root(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(workspace.published_root().join("version.txt"), "first\n").unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "second\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let receipt = super::publish_successor_content_governed(
            &pool, &vault, &envelope, &workspace, &snapshot,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(receipt.published_root().join("version.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(receipt.retired_root().join("version.txt")).unwrap(),
            "first\n"
        );
        let row = sqlx::query_as::<_, (String, String, String, i64, Option<i64>)>(
            r#"SELECT state, content_digest, vcs_commit_id,
                      successor_inode, predecessor_inode
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "completed");
        assert_eq!(row.1, receipt.content_digest());
        assert_eq!(row.2, receipt.vcs_commit_id());
        assert_eq!(row.3, i64::try_from(receipt.published_inode()).unwrap());
        assert_eq!(row.4, Some(i64::try_from(receipt.retired_inode()).unwrap()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_governed_initial_couples_ledger_before_exclusive_publication(pool: PgPool) {
        let request =
            VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-governed-initial").await)
                .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "initial\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let receipt = super::publish_initial_content_governed(
            &pool, &vault, &envelope, &workspace, &snapshot,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(receipt.published_root().join("version.txt")).unwrap(),
            "initial\n"
        );
        let published = std::fs::symlink_metadata(receipt.published_root()).unwrap();
        let row = sqlx::query_as::<_, (String, String, String, i64, Option<i64>)>(
            r#"SELECT state, content_digest, vcs_commit_id,
                      successor_inode, predecessor_inode
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "completed");
        assert_eq!(row.1, receipt.content_digest());
        assert_eq!(row.2, receipt.vcs_commit_id());
        assert_eq!(row.3, i64::try_from(published.ino()).unwrap());
        assert_eq!(row.4, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_governed_initial_preserves_a_target_that_appears_before_rename(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-governed-initial-race").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "trusted\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let error = super::publish_initial_content_governed_with_fault(
            &pool,
            &vault,
            &envelope,
            &workspace,
            &snapshot,
            super::VcsBrokerGovernedPublicationFault::InitialTargetAppearsBeforeRename,
        )
        .await
        .unwrap_err();

        assert!(error.contains("target appeared"));
        assert_eq!(
            std::fs::read_to_string(workspace.published_root().join("attacker.txt")).unwrap(),
            "preserve-me\n"
        );
        assert!(!workspace.published_root().join("version.txt").exists());
        let row = sqlx::query_as::<_, (String, Option<String>)>(
            r#"SELECT state, last_error_class
                 FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "reconciliation_required");
        assert_eq!(row.1.as_deref(), Some("filesystem_publication_unverified"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_governed_initial_rejects_publication_parent_replacement(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-governed-parent-race").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "trusted\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let error = super::publish_initial_content_governed_with_fault(
            &pool,
            &vault,
            &envelope,
            &workspace,
            &snapshot,
            super::VcsBrokerGovernedPublicationFault::PublicationParentReplacedBeforeRename,
        )
        .await
        .unwrap_err();

        assert!(error.contains("parent identity changed"));
        assert!(!workspace.published_root().exists());
        let displaced = vault
            .root()
            .join(format!("published-displaced-{}", workspace.request_id()));
        assert!(displaced
            .join(format!(".publish-{}", workspace.request_id()))
            .is_dir());
        let state = sqlx::query_scalar::<_, String>(
            r#"SELECT state FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_governed_initial_rejects_prepared_root_replacement(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-governed-prepared-race").await,
        )
        .unwrap();
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault.prepare_private_workspace(&envelope).unwrap();
        std::fs::write(workspace.worktree_root().join("version.txt"), "trusted\n").unwrap();
        let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

        let error = super::publish_initial_content_governed_with_fault(
            &pool,
            &vault,
            &envelope,
            &workspace,
            &snapshot,
            super::VcsBrokerGovernedPublicationFault::PreparedRootReplacedBeforeRename,
        )
        .await
        .unwrap_err();

        assert!(error.contains("successor identity changed"));
        assert!(!workspace.published_root().exists());
        let prepared = vault
            .published_root()
            .join(format!(".publish-{}", workspace.request_id()));
        assert_eq!(
            std::fs::read_to_string(prepared.join("attacker.txt")).unwrap(),
            "not-authorized\n"
        );
        let trusted = vault
            .published_root()
            .join(format!(".trusted-prepared-{}", workspace.request_id()));
        assert_eq!(
            std::fs::read_to_string(trusted.join("version.txt")).unwrap(),
            "trusted\n"
        );
        let state = sqlx::query_scalar::<_, String>(
            r#"SELECT state FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(envelope.request.authorization().company_id)
        .bind(envelope.request.request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_rejects_a_foreign_capability_scope(pool: PgPool) {
        let mut value = issued_request(&pool, "vcs-broker-capability-foreign").await;
        value["authorization"]["agent_id"] = json!("foreign-agent");
        let request = VcsBrokerRequest::from_json(value).unwrap();

        let error = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap_err();

        assert!(error.contains("invalid or expired"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_rejects_a_revoked_capability(pool: PgPool) {
        let value = issued_request(&pool, "vcs-broker-capability-revoked").await;
        let company_id = value["authorization"]["company_id"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_workspace_admin_revoke_capability($1,$2)")
            .bind("a".repeat(64))
            .bind(company_id)
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();
        let request = VcsBrokerRequest::from_json(value).unwrap();

        let error = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap_err();

        assert!(error.contains("invalid or expired"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_resolves_repository_source_only_from_authoritative_registration(pool: PgPool) {
        let request = VcsBrokerRequest::from_json(
            issued_request(&pool, "vcs-broker-source-authoritative").await,
        )
        .unwrap();
        let repository_id = request.authorization().repository_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };

        let source = resolve_broker_repository_source(&pool, &envelope)
            .await
            .unwrap();

        assert_eq!(
            source.canonical_root(),
            Path::new(&format!("/broker/repositories/{repository_id}"))
        );
        assert_eq!(source.root_device(), 42);
        assert_eq!(source.root_inode(), 98);
        assert_eq!(source.generation(), 7);
        assert_eq!(source.backend(), VcsBackendKind::Git);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_repository_source_resolution_rechecks_revocation(pool: PgPool) {
        let request =
            VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-source-revoked").await)
                .unwrap();
        let company_id = request.authorization().company_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_workspace_admin_revoke_capability($1,$2)")
            .bind("a".repeat(64))
            .bind(company_id)
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();

        let error = resolve_broker_repository_source(&pool, &envelope)
            .await
            .unwrap_err();

        assert!(error.contains("invalid or expired"));
    }

    fn repository_source_for(path: &Path, inode_delta: i64) -> super::VcsBrokerRepositorySource {
        let canonical_root = path.canonicalize().unwrap();
        let metadata = std::fs::symlink_metadata(&canonical_root).unwrap();
        let source_content_digest =
            super::digest_registered_repository_source(&canonical_root).unwrap();
        super::VcsBrokerRepositorySource {
            canonical_root,
            backend: VcsBackendKind::Git,
            root_device: i64::try_from(metadata.dev()).unwrap(),
            root_inode: i64::try_from(metadata.ino()).unwrap() + inode_delta,
            generation: 1,
            source_content_digest,
        }
    }

    #[test]
    fn broker_opens_and_pins_the_exact_registered_source_directory() {
        let source = tempfile::tempdir().unwrap();
        let registration = repository_source_for(source.path(), 0);

        let handle = open_broker_repository_source(&registration).unwrap();

        assert_eq!(handle.source_root(), registration.canonical_root());
        let pinned = handle.directory().metadata().unwrap();
        assert_eq!(
            i64::try_from(pinned.dev()).unwrap(),
            registration.root_device()
        );
        assert_eq!(
            i64::try_from(pinned.ino()).unwrap(),
            registration.root_inode()
        );
    }

    #[test]
    fn broker_rejects_a_symlinked_registered_source() {
        let parent = tempfile::tempdir().unwrap();
        let target = parent.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let linked = parent.path().join("linked");
        symlink(&target, &linked).unwrap();
        let target_metadata = std::fs::metadata(&target).unwrap();
        let registration = super::VcsBrokerRepositorySource {
            canonical_root: linked,
            backend: VcsBackendKind::Git,
            root_device: i64::try_from(target_metadata.dev()).unwrap(),
            root_inode: i64::try_from(target_metadata.ino()).unwrap(),
            generation: 1,
            source_content_digest: "0".repeat(64),
        };

        let error = open_broker_repository_source(&registration).unwrap_err();

        assert!(error.contains("non-symlink directory"));
    }

    #[test]
    fn broker_rejects_registered_source_inode_drift() {
        let source = tempfile::tempdir().unwrap();
        let registration = repository_source_for(source.path(), 1);

        let error = open_broker_repository_source(&registration).unwrap_err();

        assert!(error.contains("identity does not match"));
    }

    fn effective_broker_identity() -> (u32, u32) {
        (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
    }

    /// A broker-private source content tree: a 0700 root holding a 0600 file and
    /// a nested 0700 directory with its own 0600 file.
    fn broker_private_source_tree(root: &Path, uid: u32, gid: u32) -> PathBuf {
        let source = root.join("source");
        super::create_private_broker_directory(&source, uid, gid, "test source").unwrap();
        std::fs::write(source.join("a.txt"), "original\n").unwrap();
        std::fs::set_permissions(source.join("a.txt"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let nested = source.join("nested");
        super::create_private_broker_directory(&nested, uid, gid, "test nested").unwrap();
        std::fs::write(nested.join("b.txt"), "nested\n").unwrap();
        std::fs::set_permissions(nested.join("b.txt"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        source
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn workspace_clone_uses_native_clonefile_and_isolates_writes() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);

        let clone = root.path().join("clone");
        let backend =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap();
        assert_eq!(backend, super::WorkspaceCloneBackend::AppleClonefile);
        assert!(backend.is_copy_on_write());

        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
            "nested\n"
        );

        // Copy-on-write isolation: mutating or extending the clone must not reach
        // the source snapshot — the whole point of per-subagent isolation.
        std::fs::write(clone.join("a.txt"), "mutated-in-clone\n").unwrap();
        std::fs::write(clone.join("c-new.txt"), "clone-only\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "original\n"
        );
        assert!(!source.join("c-new.txt").exists());
    }

    #[test]
    fn workspace_clone_forced_fallback_is_faithful_and_isolated() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);

        let clone = root.path().join("clone-fallback");
        let backend =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap();
        assert_eq!(backend, super::WorkspaceCloneBackend::RecursiveCopy);
        assert!(!backend.is_copy_on_write());

        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
            "nested\n"
        );
        // A recursive copy is inherently independent of its source.
        std::fs::write(clone.join("a.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "original\n"
        );
    }

    #[test]
    fn workspace_clone_fallback_inherits_content_validation() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);
        // Forbidden VCS metadata the recursive copy must reject, proving the
        // fallback inherits the same containment rules as initial provisioning.
        super::create_private_broker_directory(&source.join(".git"), uid, gid, "test forbidden")
            .unwrap();

        let clone = root.path().join("clone-forbidden");
        let error =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap_err();
        assert!(
            error.contains("forbidden VCS metadata"),
            "unexpected error: {error}"
        );
        // The rejected clone is atomic — no partial tree is left behind.
        assert!(!clone.exists());
    }

    #[test]
    fn workspace_clone_refuses_an_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);
        let clone = root.path().join("clone-existing");
        super::create_private_broker_directory(&clone, uid, gid, "pre-existing").unwrap();

        let error =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap_err();
        assert!(
            error.contains("already exists"),
            "unexpected error: {error}"
        );
    }

    /// Materializes a governed published parent workspace (a 0700 broker dir
    /// with a 0600 file) directly under the vault's `published/` root, without
    /// the full envelope/snapshot machinery.
    fn published_parent_workspace(
        vault: &VcsBrokerVault,
        uid: u32,
        gid: u32,
        slug: &str,
    ) -> PathBuf {
        let parent = vault.published_root().join(slug);
        super::create_private_broker_directory(&parent, uid, gid, "test parent").unwrap();
        std::fs::write(parent.join("file.txt"), "parent-content\n").unwrap();
        std::fs::set_permissions(
            parent.join("file.txt"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        parent
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn clone_published_workspace_uses_clonefile_and_isolates() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let receipt = vault
            .clone_published_workspace(&parent_slug, &clone_slug, false)
            .unwrap();
        assert_eq!(
            receipt.backend(),
            super::WorkspaceCloneBackend::AppleClonefile
        );
        assert_eq!(receipt.clone_slug(), clone_slug);
        assert_eq!(receipt.content_digest(), parent_digest);

        let clone_root = vault.published_root().join(&clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        // Isolation: mutating the clone must not reach the parent workspace.
        std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(parent.join("file.txt")).unwrap(),
            "parent-content\n"
        );
    }

    #[test]
    fn clone_published_workspace_forced_fallback_is_faithful_and_isolated() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let receipt = vault
            .clone_published_workspace(&parent_slug, &clone_slug, true)
            .unwrap();
        assert_eq!(
            receipt.backend(),
            super::WorkspaceCloneBackend::RecursiveCopy
        );
        assert_eq!(receipt.content_digest(), parent_digest);

        let clone_root = vault.published_root().join(&clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(parent.join("file.txt")).unwrap(),
            "parent-content\n"
        );
    }

    #[test]
    fn clone_published_workspace_rejects_ungoverned_slugs() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);

        // An ungoverned target slug (path separator) must be refused before any
        // filesystem work — a clone can never name an arbitrary published child.
        let error = vault
            .clone_published_workspace(&parent_slug, "../escape", true)
            .unwrap_err();
        assert!(
            error.contains("governed workspace slug"),
            "unexpected error: {error}"
        );
        // An ungoverned parent slug is likewise refused.
        let error = vault
            .clone_published_workspace("not-a-workspace", &clone_slug, true)
            .unwrap_err();
        assert!(
            error.contains("governed workspace slug"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn clone_published_workspace_refuses_existing_target() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        super::create_private_broker_directory(
            &vault.published_root().join(&clone_slug),
            identity.uid(),
            identity.gid(),
            "pre-existing clone",
        )
        .unwrap();

        let error = vault
            .clone_published_workspace(&parent_slug, &clone_slug, false)
            .unwrap_err();
        assert!(
            error.contains("already exists"),
            "unexpected error: {error}"
        );
    }

    struct CloneLedgerScope {
        company_id: Uuid,
        repository_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        parent_slug: String,
        clone_slug: String,
    }

    /// Sets up the FK prerequisites for a clone-ledger registration — a company,
    /// task, agent run, and a registered repository (generation 7) — and derives
    /// governed parent/clone workspace slugs. Does NOT issue the clone
    /// capability; each test issues (or withholds) it to exercise the gate.
    async fn clone_ledger_scope(pool: &PgPool, marker: &str) -> CloneLedgerScope {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Clone provisioning', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let parent = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
            task_id,
            run_id,
            "parent-agent",
            3,
        )
        .unwrap();
        let clone = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
            task_id,
            run_id,
            "clone-agent",
            3,
        )
        .unwrap();
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();
        CloneLedgerScope {
            company_id,
            repository_id,
            task_id,
            run_id,
            parent_slug: parent.slug().to_string(),
            clone_slug: clone.slug().to_string(),
        }
    }

    /// Issues the clone's own scoped capability (agent `clone-agent`, generation
    /// 3, the clone's slug) — the per-clone capability the broker asserts.
    async fn issue_clone_capability(
        pool: &PgPool,
        scope: &CloneLedgerScope,
        capability_hash: &str,
    ) {
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6, now() + interval '1 hour')"#,
        )
        .bind(capability_hash)
        .bind(scope.company_id)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind(&scope.clone_slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();
    }

    /// Registers the clone through the governed broker path: SET LOCAL ROLE
    /// hsm_vcs_broker, then the capability-asserting SECURITY DEFINER function.
    async fn register_clone(
        pool: &PgPool,
        scope: &CloneLedgerScope,
        capability_hash: &str,
        clone_backend: &str,
    ) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *tx)
            .await
            .unwrap();
        let result = sqlx::query(
            r#"SELECT company_vcs_broker_register_workspace_clone(
               $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6,$7,$8,$9,10,20,30,40)"#,
        )
        .bind(capability_hash)
        .bind(scope.company_id)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind(&scope.parent_slug)
        .bind(&scope.clone_slug)
        .bind(clone_backend)
        .bind("0".repeat(64))
        .execute(&mut *tx)
        .await;
        match result {
            Ok(_) => {
                tx.commit().await.unwrap();
                Ok(())
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_records_row_and_created_event(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-ok").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();

        let (parent, clone_backend, state): (String, String, String) = sqlx::query_as(
            "SELECT parent_workspace_slug, clone_backend, state
               FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(parent, scope.parent_slug);
        assert_eq!(clone_backend, "apple_clonefile");
        assert_eq!(state, "created");

        // Exactly one append-only 'created' event carries the backend slug.
        let (kind, event_backend): (String, String) = sqlx::query_as(
            "SELECT kind, evidence->>'clone_backend'
               FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(kind, "created");
        assert_eq!(event_backend, "apple_clonefile");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_without_capability_is_refused(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-nocap").await;
        // No capability issued for the clone scope -> assert_capability refuses.
        let error = register_clone(&pool, &scope, &"c".repeat(64), "recursive_copy")
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("capability"),
            "unexpected error: {error}"
        );
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_is_idempotent(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-idem").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();
        // An identical re-registration collapses to a no-op: still one row, one
        // event, no second receipt.
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();
        let rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 1);
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_direct_dml_is_blocked(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-dml").await;
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *tx)
            .await
            .unwrap();
        // A direct INSERT (bypassing the SECURITY DEFINER function) must be
        // refused by the ledger DML guard even as the broker role.
        let error = sqlx::query(
            r#"INSERT INTO company_vcs_broker_workspace_clones
               (company_id, clone_workspace_slug, parent_workspace_slug, repository_id,
                repository_generation, task_id, run_id, agent_id, generation, backend,
                clone_backend, content_digest, parent_device, parent_inode,
                clone_device, clone_inode)
               VALUES ($1,$2,$3,$4,7,$5,$6,'clone-agent',3,'git','apple_clonefile',$7,10,20,30,40)"#,
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .bind(&scope.parent_slug)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind("0".repeat(64))
        .execute(&mut *tx)
        .await
        .unwrap_err();
        // The broker role has EXECUTE on the register function but NO table-DML
        // grant, so a direct write is refused at the privilege check; the
        // direct-DML trigger guard is the second layer (for the ledger owner).
        let message = error.to_string();
        assert!(
            message.contains("permission denied")
                || message.contains("direct Company OS VCS ledger DML is not permitted"),
            "unexpected error: {error}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_governed_workspace_clone_materializes_and_registers(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-wire-ok").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;

        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            // Forced fallback keeps the backend deterministic across filesystems.
            force_fallback: true,
        };
        let receipt = super::provision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        assert_eq!(receipt.clone_slug(), scope.clone_slug);
        assert_eq!(receipt.content_digest(), parent_digest);

        // Filesystem: the clone is published under its own slug and faithful.
        let clone_root = vault.published_root().join(&scope.clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );

        // Ledger: exactly one clone row + 'created' event carrying the backend.
        let (clone_backend, state): (String, String) = sqlx::query_as(
            "SELECT clone_backend, state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(clone_backend, "recursive_copy");
        assert_eq!(state, "created");
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_governed_workspace_clone_tears_down_on_ledger_refusal(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-wire-noreg").await;
        // Deliberately DO NOT issue the clone capability: registration is refused
        // AFTER the clone is materialized, so the clone must be torn down.
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);

        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            force_fallback: true,
        };
        let error = super::provision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(error.contains("capability"), "unexpected error: {error}");
        // No ungoverned artifact survives: the published clone is gone and the
        // ledger has no row.
        assert!(!vault.published_root().join(&scope.clone_slug).exists());
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }

    /// Provisions a governed clone end-to-end and returns the live vault (with
    /// its backing TempDir kept alive), scope, and request so a test can then
    /// deprovision it. Uses the forced fallback for a deterministic backend.
    async fn provisioned_clone(
        pool: &PgPool,
        marker: &str,
    ) -> (
        tempfile::TempDir,
        VcsBrokerVault,
        CloneLedgerScope,
        super::VcsBrokerCloneRequest,
    ) {
        let scope = clone_ledger_scope(pool, marker).await;
        issue_clone_capability(pool, &scope, &"c".repeat(64)).await;
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            force_fallback: true,
        };
        super::provision_governed_workspace_clone(&vault, pool, &request)
            .await
            .unwrap();
        (root, vault, scope, request)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_governed_workspace_clone_transitions_and_removes(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-ok").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        assert!(clone_root.exists());

        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();

        // Filesystem: the published clone is gone.
        assert!(!clone_root.exists());
        // Ledger: state torn_down, with a 'created' then 'torn_down' event trail.
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "torn_down");
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(kinds, vec!["created".to_string(), "torn_down".to_string()]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_without_capability_is_refused(pool: PgPool) {
        let (_root, vault, scope, mut request) =
            provisioned_clone(&pool, "clone-teardown-nocap").await;
        // A capability hash that was never issued -> teardown refused, before any
        // mutation.
        request.capability_hash = "d".repeat(64);
        let error = super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(error.contains("capability"), "unexpected error: {error}");
        // Nothing changed: the clone is still published and the ledger 'created'.
        assert!(vault.published_root().join(&scope.clone_slug).exists());
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "created");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_is_idempotent(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-idem").await;
        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        // A second teardown is a no-op: no error, still torn_down, one torn_down
        // event (no duplicate receipt).
        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "torn_down");
        let torn: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND kind='torn_down'",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(torn, 1);
    }

    #[test]
    fn broker_import_uses_the_pinned_source_after_same_path_replacement() {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(source.join(".git")).unwrap();
        std::fs::write(source.join(".git/config"), "trusted-metadata\n").unwrap();
        std::fs::write(source.join("payload.txt"), "trusted-content\n").unwrap();
        let registration = repository_source_for(&source, 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        let original = source_parent.path().join("original");
        std::fs::rename(&source, &original).unwrap();
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("payload.txt"), "attacker-content\n").unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        let imported = vault
            .import_repository_snapshot(&handle, &workspace)
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(imported.join("payload.txt")).unwrap(),
            "trusted-content\n"
        );
        assert_eq!(
            std::fs::read_to_string(imported.join(".git/config")).unwrap(),
            "trusted-metadata\n"
        );
    }

    #[test]
    fn broker_import_preserves_a_contained_relative_symlink() {
        let source = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("target.txt"), "trusted\n").unwrap();
        symlink("target.txt", source.path().join("link.txt")).unwrap();
        let registration = repository_source_for(source.path(), 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        let imported = vault
            .import_repository_snapshot(&handle, &workspace)
            .unwrap();

        assert_eq!(
            std::fs::read_link(imported.join("link.txt")).unwrap(),
            PathBuf::from("target.txt")
        );
    }

    #[test]
    fn broker_import_breaks_source_hardlink_aliases() {
        let parent = tempfile::tempdir().unwrap();
        let source = parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let first = source.join("first.txt");
        let second = source.join("second.txt");
        std::fs::write(&first, "trusted\n").unwrap();
        std::fs::hard_link(&first, &second).unwrap();
        assert_eq!(
            std::fs::metadata(&first).unwrap().ino(),
            std::fs::metadata(&second).unwrap().ino()
        );
        let registration = repository_source_for(&source, 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        vault
            .import_repository_snapshot(&handle, &workspace)
            .unwrap();
        std::fs::write(&first, "attacker\n").unwrap();

        let imported_first = workspace.repository_root().join("first.txt");
        let imported_second = workspace.repository_root().join("second.txt");
        assert_ne!(
            std::fs::metadata(&imported_first).unwrap().ino(),
            std::fs::metadata(&imported_second).unwrap().ino()
        );
        assert_eq!(
            std::fs::read_to_string(imported_first).unwrap(),
            "trusted\n"
        );
        assert_eq!(
            std::fs::read_to_string(imported_second).unwrap(),
            "trusted\n"
        );
    }

    #[test]
    fn broker_import_rejects_source_bytes_that_drift_from_registered_digest() {
        let source = tempfile::tempdir().unwrap();
        let payload = source.path().join("payload.txt");
        std::fs::write(&payload, "trusted\n").unwrap();
        let registration = repository_source_for(source.path(), 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        std::fs::write(&payload, "hostile\n").unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        let error = vault
            .import_repository_snapshot(&handle, &workspace)
            .unwrap_err();

        assert!(error.contains("registered immutable digest"));
        assert!(!workspace.repository_root().exists());
        assert!(!vault
            .repositories_root()
            .join(format!(".import-{}", workspace.request_id()))
            .exists());
    }

    #[test]
    fn broker_reuses_an_identical_repository_generation_without_leaking_import_stages() {
        let source = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("payload.txt"), "stable\n").unwrap();
        let registration = repository_source_for(source.path(), 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        vault.import_repository_snapshot(&handle, &first).unwrap();
        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();

        let reused = vault.import_repository_snapshot(&handle, &second).unwrap();

        assert_eq!(reused, first.repository_root());
        assert!(!vault
            .repositories_root()
            .join(format!(".import-{second_request}"))
            .exists());
    }

    #[test]
    fn broker_rejects_content_drift_within_a_repository_generation_and_cleans_import() {
        let source = tempfile::tempdir().unwrap();
        let payload = source.path().join("payload.txt");
        std::fs::write(&payload, "first\n").unwrap();
        let registration = repository_source_for(source.path(), 0);
        let handle = open_broker_repository_source(&registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let first = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        vault.import_repository_snapshot(&handle, &first).unwrap();
        std::fs::write(&payload, "second\n").unwrap();
        let second_request = Uuid::new_v4();
        let second = vault
            .prepare_private_workspace(&authorized_envelope_with_request_id(second_request))
            .unwrap();

        let error = vault
            .import_repository_snapshot(&handle, &second)
            .unwrap_err();

        assert!(error.contains("registered immutable digest"));
        assert!(!vault
            .repositories_root()
            .join(format!(".import-{second_request}"))
            .exists());
        assert_eq!(
            std::fs::read_to_string(first.repository_root().join("payload.txt")).unwrap(),
            "first\n"
        );
    }

    #[test]
    fn broker_import_rejects_an_escaping_symlink() {
        let parent = tempfile::tempdir().unwrap();
        let source = parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        symlink("../outside", source.join("escape")).unwrap();
        let metadata = std::fs::symlink_metadata(&source).unwrap();
        let registration = super::VcsBrokerRepositorySource {
            canonical_root: source.canonicalize().unwrap(),
            backend: VcsBackendKind::Git,
            root_device: i64::try_from(metadata.dev()).unwrap(),
            root_inode: i64::try_from(metadata.ino()).unwrap(),
            generation: 1,
            source_content_digest: "0".repeat(64),
        };
        let handle = open_broker_repository_source(&registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();

        let error = vault
            .import_repository_snapshot(&handle, &workspace)
            .unwrap_err();

        assert!(error.contains("symlink escapes"));
        assert!(!workspace.repository_root().exists());
        assert!(!vault
            .repositories_root()
            .join(format!(".import-{}", workspace.request_id()))
            .exists());
    }

    fn executable_fixture() -> (tempfile::TempDir, PathBuf, String) {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("tool");
        let bytes = b"#!/bin/sh\nexit 0\n";
        std::fs::write(&executable, bytes).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let digest = format!("{:x}", Sha256::digest(bytes));
        (directory, executable, digest)
    }

    #[test]
    fn broker_pins_an_operator_approved_executable_in_the_private_vault() {
        let (_source_directory, executable, digest) = executable_fixture();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

        let pinned = vault
            .pin_executable(super::VcsBrokerExecutableKind::Git, &executable, &digest)
            .unwrap();

        assert_eq!(pinned.path(), vault.executables_root().join("git"));
        assert_eq!(pinned.digest(), digest);
        assert_eq!(
            std::fs::symlink_metadata(pinned.path()).unwrap().mode() & 0o7777,
            0o700
        );
        pinned.verify().unwrap();
    }

    #[test]
    fn broker_rejects_an_unapproved_executable_digest() {
        let (_source_directory, executable, _) = executable_fixture();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

        let error = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                &executable,
                &"0".repeat(64),
            )
            .unwrap_err();

        assert!(error.contains("digest does not match"));
        assert!(!vault.executables_root().join("git").exists());
    }

    #[test]
    fn broker_rejects_a_symlinked_executable_source() {
        let (source_directory, executable, digest) = executable_fixture();
        let linked = source_directory.path().join("linked");
        symlink(&executable, &linked).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

        let error = vault
            .pin_executable(super::VcsBrokerExecutableKind::Git, &linked, &digest)
            .unwrap_err();

        assert!(error.contains("non-symlink regular file"));
    }

    #[test]
    fn broker_detects_pinned_executable_path_replacement() {
        let (_source_directory, executable, digest) = executable_fixture();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let pinned = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Jujutsu,
                &executable,
                &digest,
            )
            .unwrap();
        std::fs::remove_file(pinned.path()).unwrap();
        std::fs::write(pinned.path(), b"attacker").unwrap();
        std::fs::set_permissions(pinned.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

        let error = pinned.verify().unwrap_err();

        assert!(error.contains("identity changed"));
    }

    fn file_sha256(path: &Path) -> String {
        let file = std::fs::File::open(path).unwrap();
        super::digest_open_file(&file).unwrap()
    }

    fn run_fixture_git(root: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("/usr/bin/git")
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    #[cfg(target_os = "macos")]
    fn compile_broker_sandbox_probe(root: &Path) -> PathBuf {
        let source = root.join("sandbox-probe.c");
        let executable = root.join("sandbox-probe");
        std::fs::write(
            &source,
            r#"#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

static int denied(void) { return errno == EPERM || errno == EACCES; }
static int denied_or_closed(void) { return denied() || errno == EBADF; }

int main(int argc, char **argv) {
    if (argc != 5) return 90;
    int fd = open(argv[1], O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd >= 0) { close(fd); return 10; }
    if (!denied()) return 11;

    if (rename(argv[2], argv[3]) == 0) return 20;
    if (!denied()) return 21;

    int socket_fd = socket(AF_INET, SOCK_STREAM, 0);
    if (socket_fd >= 0) {
        struct sockaddr_in address;
        memset(&address, 0, sizeof(address));
        address.sin_family = AF_INET;
        address.sin_port = htons(9);
        address.sin_addr.s_addr = htonl(0x7f000001);
        if (connect(socket_fd, (struct sockaddr *)&address, sizeof(address)) == 0) return 30;
        if (!denied()) return 31;
        close(socket_fd);
    } else if (!denied()) {
        return 32;
    }

    pid_t child = fork();
    if (child < 0) return denied() ? 0 : 40;
    if (child == 0) {
        execl("/bin/sh", "sh", "-c", "exit 73", (char *)0);
        _exit(denied() ? 0 : 41);
    }
    int status = 0;
    if (waitpid(child, &status, 0) < 0) return 42;
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) return 43;

    int inherited = atoi(argv[4]);
    if (write(inherited, "X", 1) >= 0) return 50;
    return denied_or_closed() ? 0 : 51;
}
"#,
        )
        .unwrap();
        let output = std::process::Command::new("/usr/bin/clang")
            .args(["-O2", "-Wall", "-Wextra", "-o"])
            .arg(&executable)
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "sandbox probe compilation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }

    fn actual_git_path() -> &'static Path {
        let command_line_tools = Path::new("/Library/Developer/CommandLineTools/usr/bin/git");
        if command_line_tools.is_file() {
            command_line_tools
        } else {
            Path::new("/usr/bin/git")
        }
    }

    fn actual_jj_path() -> PathBuf {
        Path::new("/opt/homebrew/bin/jj").canonicalize().unwrap()
    }

    #[tokio::test]
    async fn broker_runs_pinned_git_with_external_private_metadata() {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "broker-private\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let expected_head = run_fixture_git(&source, &["rev-parse", "HEAD"]);
        run_fixture_git(
            &source,
            &["clone", "--quiet", "--no-hardlinks", ".", "nested"],
        );
        assert_eq!(
            run_fixture_git(&source.join("nested"), &["rev-parse", "HEAD"]),
            expected_head
        );
        let source_registration = repository_source_for(&source, 0);
        let source_handle = open_broker_repository_source(&source_registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        vault
            .import_repository_snapshot(&source_handle, &workspace)
            .unwrap();
        let imported_digest =
            super::digest_broker_content_root(workspace.repository_root()).unwrap();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();

        let initialized = super::initialize_pinned_git_workspace(&git, &workspace)
            .await
            .unwrap();

        assert_eq!(
            super::digest_broker_content_root(workspace.repository_root()).unwrap(),
            imported_digest,
            "Git must not mutate the reusable imported mirror"
        );
        assert_eq!(initialized.head_id(), expected_head);
        assert_eq!(
            std::fs::read_to_string(workspace.worktree_root().join("payload.txt")).unwrap(),
            "broker-private\n"
        );
        assert!(!workspace.worktree_root().join(".git").exists());
        assert!(!workspace.worktree_root().join("nested").exists());
        assert_eq!(
            initialized.git_dir(),
            workspace.repository_root().join(".git")
        );
        assert!(initialized
            .index_file()
            .starts_with(workspace.metadata_root()));
        let snapshot = initialized.verified_snapshot();
        assert_eq!(snapshot.backend, VcsBackendKind::Git);
        assert_eq!(snapshot.commit_id, expected_head);
        assert_eq!(snapshot.change_id, None);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn broker_child_sandbox_denies_vault_escape_parent_rename_network_and_exec() {
        let fixture = tempfile::tempdir().unwrap();
        let probe = compile_broker_sandbox_probe(fixture.path());
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        super::create_private_broker_directory(
            workspace.repository_root(),
            identity.uid(),
            identity.gid(),
            "sandbox probe repository",
        )
        .unwrap();
        let command_temp = workspace.metadata_root().join("probe-tmp");
        super::create_private_broker_directory(
            &command_temp,
            identity.uid(),
            identity.gid(),
            "sandbox probe temp",
        )
        .unwrap();
        let pinned = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                &probe,
                &file_sha256(&probe),
            )
            .unwrap();
        let forbidden = vault.root().join("forbidden-by-seatbelt");
        let preopened_path = vault.root().join("preopened-by-parent");
        std::fs::write(&preopened_path, "sealed\n").unwrap();
        let preopened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&preopened_path)
            .unwrap();
        let preopened_fd = preopened.as_raw_fd();
        assert_eq!(unsafe { libc::fcntl(preopened_fd, libc::F_SETFD, 0) }, 0);
        let escaped = workspace.stage_root().join("escaped-worktree");
        let forbidden_arg = forbidden.to_string_lossy().into_owned();
        let worktree_arg = workspace.worktree_root().to_string_lossy().into_owned();
        let escaped_arg = escaped.to_string_lossy().into_owned();
        let preopened_arg = preopened_fd.to_string();

        super::run_pinned_git_command(
            &pinned,
            &workspace,
            &workspace.repository_root().join(".git"),
            &workspace.metadata_root().join("unused-index"),
            &command_temp,
            &[&forbidden_arg, &worktree_arg, &escaped_arg, &preopened_arg],
        )
        .await
        .unwrap();

        assert!(!forbidden.exists());
        assert_eq!(
            std::fs::read_to_string(&preopened_path).unwrap(),
            "sealed\n"
        );
        assert!(workspace.worktree_root().is_dir());
        assert!(!escaped.exists());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn broker_child_sandbox_denies_directory_fd_escape() {
        let fixture = tempfile::tempdir().unwrap();
        let probe = compile_broker_sandbox_probe(fixture.path());
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_envelope())
            .unwrap();
        super::create_private_broker_directory(
            workspace.repository_root(),
            identity.uid(),
            identity.gid(),
            "sandbox probe repository",
        )
        .unwrap();
        let command_temp = workspace.metadata_root().join("probe-tmp");
        super::create_private_broker_directory(
            &command_temp,
            identity.uid(),
            identity.gid(),
            "sandbox probe temp",
        )
        .unwrap();
        let pinned = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                &probe,
                &file_sha256(&probe),
            )
            .unwrap();
        // Open a directory fd (O_EVTONLY on macOS) and verify it is inherited
        // but does not grant write authority — same as file fd, confirming the
        // sandbox generalizes beyond file descriptors.
        let dir_fd = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EVTONLY)
            .open(vault.root())
            .unwrap();
        let dir_fd_raw = dir_fd.as_raw_fd();
        assert_eq!(unsafe { libc::fcntl(dir_fd_raw, libc::F_SETFD, 0) }, 0);
        let forbidden = vault.root().join("forbidden-by-dirfd");
        let forbidden_arg = forbidden.to_string_lossy().into_owned();
        let dir_fd_arg = dir_fd_raw.to_string();
        let worktree_arg = workspace.worktree_root().to_string_lossy().into_owned();
        let dummy_arg = workspace.stage_root().join("dummy-escape-target");
        // The probe renames argv[2] -> argv[3] and requires the failure to be a
        // sandbox denial (EPERM/EACCES). The source must therefore EXIST: a
        // missing source yields ENOENT, which the probe correctly refuses to
        // accept as a denial (exit 21).
        std::fs::write(&dummy_arg, b"escape-source\n").unwrap();
        let dummy_arg_str = dummy_arg.to_string_lossy().into_owned();

        // The probe inherits the directory fd and attempts write(inherited_fd).
        // The sandbox denies it — proving directory fds don't bypass the policy.
        super::run_pinned_git_command(
            &pinned,
            &workspace,
            &workspace.repository_root().join(".git"),
            &workspace.metadata_root().join("unused-index"),
            &command_temp,
            &[&forbidden_arg, &dummy_arg_str, &worktree_arg, &dir_fd_arg],
        )
        .await
        .unwrap();

        assert!(!forbidden.exists());
        // The rename was denied, so the source survives in the stage root and the
        // worktree root was not replaced by it.
        assert!(dummy_arg.exists());
        assert!(workspace.worktree_root().is_dir());
    }

    #[tokio::test]
    async fn broker_runs_pinned_jujutsu_with_private_store_and_working_copy() {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "broker-private-jj\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let expected_head = run_fixture_git(&source, &["rev-parse", "HEAD"]);
        run_fixture_git(
            &source,
            &["clone", "--quiet", "--no-hardlinks", ".", "nested"],
        );
        assert_eq!(
            run_fixture_git(&source.join("nested"), &["rev-parse", "HEAD"]),
            expected_head
        );
        let source_registration = repository_source_for(&source, 0);
        let source_handle = open_broker_repository_source(&source_registration).unwrap();
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let workspace = vault
            .prepare_private_workspace(&authorized_jujutsu_envelope())
            .unwrap();
        vault
            .import_repository_snapshot(&source_handle, &workspace)
            .unwrap();
        let imported_digest =
            super::digest_broker_content_root(workspace.repository_root()).unwrap();
        let jj_path = actual_jj_path();
        assert!(jj_path.is_file(), "real jj executable is required");
        let jj = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Jujutsu,
                &jj_path,
                &file_sha256(&jj_path),
            )
            .unwrap();

        let initialized = super::initialize_pinned_jj_workspace(&jj, &workspace)
            .await
            .unwrap();

        assert_eq!(
            super::digest_broker_content_root(workspace.repository_root()).unwrap(),
            imported_digest,
            "Jujutsu must not mutate the reusable imported mirror"
        );
        assert_eq!(initialized.commit_id(), expected_head);
        assert!(!initialized.change_id().is_empty());
        assert!(initialized
            .store_root()
            .starts_with(workspace.metadata_root()));
        assert!(initialized.store_root().join("store").is_dir());
        assert_eq!(
            std::fs::read_to_string(workspace.worktree_root().join("payload.txt")).unwrap(),
            "broker-private-jj\n"
        );
        assert!(!workspace.worktree_root().join(".git").exists());
        assert!(!workspace.worktree_root().join(".jj").exists());
        assert!(!workspace.worktree_root().join("nested").exists());
        assert!(workspace.metadata_root().join("jj-repository/.jj").is_dir());
        let snapshot = initialized.verified_snapshot();
        assert_eq!(snapshot.backend, VcsBackendKind::Jujutsu);
        assert_eq!(snapshot.commit_id, expected_head);
        assert_eq!(snapshot.change_id.as_deref(), Some(initialized.change_id()));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_provisioner_runs_real_git_to_a_completed_typed_receipt(pool: PgPool) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "service-provisioned\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let expected_head = run_fixture_git(&source, &["rev-parse", "HEAD"]);
        let request = VcsBrokerRequest::from_json(
            issued_request_for_source(&pool, "vcs-broker-real-provisioner", &source).await,
        )
        .unwrap();
        let company_id = request.authorization().company_id;
        let request_id = request.request_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let published_parent = vault.published_root().to_path_buf();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, None).unwrap();

        let response = provisioner.provision(&pool, envelope).await.unwrap();

        assert_eq!(response.request_id(), request_id);
        assert_eq!(response.vcs_commit_id(), Some(expected_head.as_str()));
        assert_eq!(response.error_class(), None);
        let workspace_slug = response.workspace_slug().unwrap();
        assert_eq!(
            std::fs::read_to_string(published_parent.join(workspace_slug).join("payload.txt"))
                .unwrap(),
            "service-provisioned\n"
        );
        let wire = serde_json::to_string(&response).unwrap();
        assert!(!wire.contains(source.to_string_lossy().as_ref()));
        assert!(!wire.contains(vault_root.path().to_string_lossy().as_ref()));
        let state = sqlx::query_scalar::<_, String>(
            r#"SELECT state FROM company_vcs_broker_publications
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(company_id)
        .bind(request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_replays_a_completed_request_without_reopening_the_source(pool: PgPool) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "replay-safe\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let request_value =
            issued_request_for_source(&pool, "vcs-broker-idempotent-replay", &source).await;
        let first_request = VcsBrokerRequest::from_json(request_value.clone()).unwrap();
        let request_id = first_request.request_id;
        let first_authorization =
            authorize_broker_request(&pool, &first_request, verified_test_peer())
                .await
                .unwrap();
        let first_envelope = super::AuthorizedVcsBrokerEnvelope {
            request: first_request,
            authorization: first_authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let staging_root = vault.staging_root().to_path_buf();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, None).unwrap();

        let first = provisioner.provision(&pool, first_envelope).await.unwrap();
        assert!(!staging_root.join(format!("stage-{request_id}")).exists());
        let displaced = source_parent.path().join("source-unavailable");
        std::fs::rename(&source, &displaced).unwrap();
        let replay_request = VcsBrokerRequest::from_json(request_value.clone()).unwrap();
        let replay_authorization =
            authorize_broker_request(&pool, &replay_request, verified_test_peer())
                .await
                .unwrap();
        let replay_envelope = super::AuthorizedVcsBrokerEnvelope {
            request: replay_request,
            authorization: replay_authorization,
        };

        let replay = provisioner.provision(&pool, replay_envelope).await.unwrap();

        assert_eq!(replay.request_id(), first.request_id());
        assert_eq!(replay.workspace_slug(), first.workspace_slug());
        assert_eq!(replay.content_digest(), first.content_digest());
        assert_eq!(replay.vcs_commit_id(), first.vcs_commit_id());
        assert_eq!(replay.vcs_change_id(), first.vcs_change_id());
        assert!(!staging_root.join(format!("stage-{request_id}")).exists());

        let owner = std::fs::metadata(provisioner.vault.root()).unwrap();
        let completed_stage = staging_root.join(format!("stage-{request_id}"));
        let orphan_request_id = Uuid::new_v4();
        let orphan_stage = staging_root.join(format!("stage-{orphan_request_id}"));
        for stage in [&completed_stage, &orphan_stage] {
            super::create_private_broker_directory(
                stage,
                owner.uid(),
                owner.gid(),
                "recovery cleanup fixture",
            )
            .unwrap();
            super::create_private_broker_directory(
                &stage.join("metadata"),
                owner.uid(),
                owner.gid(),
                "recovery cleanup metadata fixture",
            )
            .unwrap();
            super::create_private_broker_directory(
                &stage.join("worktree"),
                owner.uid(),
                owner.gid(),
                "recovery cleanup worktree fixture",
            )
            .unwrap();
        }
        let mut recovery = super::VcsBrokerRecoverySession::acquire(&pool)
            .await
            .unwrap();
        let report = recovery
            .reconcile_all(&provisioner.vault, 10)
            .await
            .unwrap();
        assert_eq!(report.recovered(), 0);
        assert!(!completed_stage.exists());
        assert!(!orphan_stage.exists());
        drop(recovery);

        let conflicting_request_id = Uuid::new_v4();
        let mut conflicting_value = request_value.clone();
        conflicting_value["request_id"] = json!(conflicting_request_id.to_string());
        let conflicting_request = VcsBrokerRequest::from_json(conflicting_value).unwrap();
        let conflicting_authorization =
            authorize_broker_request(&pool, &conflicting_request, verified_test_peer())
                .await
                .unwrap();
        let conflicting_envelope = super::AuthorizedVcsBrokerEnvelope {
            request: conflicting_request,
            authorization: conflicting_authorization,
        };

        let conflict = provisioner
            .provision(&pool, conflicting_envelope)
            .await
            .unwrap_err();

        assert!(conflict.contains("explicit successor operation is required"));
        assert!(!staging_root
            .join(format!("stage-{conflicting_request_id}"))
            .exists());

        let published = provisioner
            .vault
            .published_root()
            .join(first.workspace_slug().unwrap());
        std::fs::write(published.join("payload.txt"), "tampered\n").unwrap();
        let tampered_request = VcsBrokerRequest::from_json(request_value).unwrap();
        let tampered_authorization =
            authorize_broker_request(&pool, &tampered_request, verified_test_peer())
                .await
                .unwrap();
        let tampered_envelope = super::AuthorizedVcsBrokerEnvelope {
            request: tampered_request,
            authorization: tampered_authorization,
        };

        let tampered = provisioner
            .provision(&pool, tampered_envelope)
            .await
            .unwrap_err();

        assert!(tampered.contains("completed publication proof drifted"));
        let state = sqlx::query_scalar::<_, String>(
            "SELECT state FROM company_vcs_broker_publications WHERE request_id=$1",
        )
        .bind(request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_provisioner_runs_real_jujutsu_to_a_completed_typed_receipt(pool: PgPool) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "jj-service-provisioned\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let expected_head = run_fixture_git(&source, &["rev-parse", "HEAD"]);
        let request = VcsBrokerRequest::from_json(
            issued_request_for_source_backend(
                &pool,
                "vcs-broker-real-jj-provisioner",
                &source,
                VcsBackendKind::Jujutsu,
            )
            .await,
        )
        .unwrap();
        let request_id = request.request_id;
        let authorization = authorize_broker_request(&pool, &request, verified_test_peer())
            .await
            .unwrap();
        let envelope = super::AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let vault_root = broker_vault_fixture();
        let identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault =
            VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
        let published_parent = vault.published_root().to_path_buf();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let jj_path = actual_jj_path();
        let jj = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Jujutsu,
                &jj_path,
                &file_sha256(&jj_path),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, Some(jj)).unwrap();

        let response = provisioner.provision(&pool, envelope).await.unwrap();

        assert_eq!(response.request_id(), request_id);
        assert_eq!(response.vcs_commit_id(), Some(expected_head.as_str()));
        assert!(response
            .vcs_change_id()
            .is_some_and(|change| !change.is_empty()));
        assert_eq!(response.error_class(), None);
        assert_eq!(
            std::fs::read_to_string(
                published_parent
                    .join(response.workspace_slug().unwrap())
                    .join("payload.txt")
            )
            .unwrap(),
            "jj-service-provisioned\n"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_socket_dispatches_real_git_and_returns_completed_receipt(pool: PgPool) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "socket-provisioned\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let expected_head = run_fixture_git(&source, &["rev-parse", "HEAD"]);
        let request = VcsBrokerRequest::from_json(
            issued_request_for_source(&pool, "vcs-broker-real-socket", &source).await,
        )
        .unwrap();
        let request_id = request.request_id;
        let vault_root = broker_vault_fixture();
        let vault_identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault = VcsBrokerVault::open(
            vault_root.path(),
            vault_identity.uid(),
            vault_identity.gid(),
        )
        .unwrap();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, None).unwrap();
        let socket_directory = broker_socket_directory();
        let socket_identity = std::fs::metadata(socket_directory.path()).unwrap();
        let socket = socket_directory.path().join("dispatch.sock");
        let peer_policy =
            VcsBrokerPeerPolicy::new(socket_identity.uid(), socket_identity.gid()).unwrap();
        let server = VcsBrokerServer::bind(
            &socket,
            socket_identity.uid(),
            socket_identity.gid(),
            peer_policy,
        )
        .unwrap();
        let server_pool = pool.clone();
        let serve = tokio::spawn(async move { server.serve_one(&server_pool, &provisioner).await });
        let client_socket = socket.clone();
        let client = tokio::task::spawn_blocking(move || {
            let mut client = VcsBrokerClient::connect(
                &client_socket,
                socket_identity.uid(),
                socket_identity.gid(),
            )
            .unwrap();
            client.send_request(&request).unwrap();
            client.read_response().unwrap()
        });

        let response = client.await.unwrap();
        serve.await.unwrap().unwrap();

        assert_eq!(response.request_id(), request_id);
        assert_eq!(response.vcs_commit_id(), Some(expected_head.as_str()));
        assert_eq!(response.error_class(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_checkpoint_and_restore_round_trip_failed_execute(pool: PgPool) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "before execute\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let base = issued_request_for_source(&pool, "vcs-broker-rewind-roundtrip", &source).await;
        let company_id: Uuid =
            serde_json::from_value(base["authorization"]["company_id"].clone()).unwrap();
        let repository_id: Uuid =
            serde_json::from_value(base["authorization"]["repository_id"].clone()).unwrap();
        let task_id: Uuid =
            serde_json::from_value(base["authorization"]["task_id"].clone()).unwrap();
        let run_id: Uuid = serde_json::from_value(base["authorization"]["run_id"].clone()).unwrap();
        let capability = crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability::from_bearer_hash(
            base["authorization"]["capability_hash"].as_str().unwrap(),
        )
        .unwrap();
        let vault_root = broker_vault_fixture();
        let vault_identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault = VcsBrokerVault::open(
            vault_root.path(),
            vault_identity.uid(),
            vault_identity.gid(),
        )
        .unwrap();
        let published_parent = vault.published_root().to_path_buf();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, None).unwrap();

        let provision_request = VcsBrokerRequest::from_json(base.clone()).unwrap();
        let provision_authorization =
            authorize_broker_request(&pool, &provision_request, verified_test_peer())
                .await
                .unwrap();
        let provision_response = provisioner
            .provision(
                &pool,
                super::AuthorizedVcsBrokerEnvelope {
                    request: provision_request,
                    authorization: provision_authorization,
                },
            )
            .await
            .unwrap();
        let workspace_slug = provision_response.workspace_slug().unwrap().to_string();
        let published = published_parent.join(&workspace_slug);
        let canonical_source = source.canonicalize().unwrap();
        let source_metadata = std::fs::symlink_metadata(&canonical_source).unwrap();
        let intent_request = crate::company_os::vcs_workspace_ledger::VcsWorkspaceIntentRequest {
            mutation_capability: capability.clone(),
            company_id,
            repository_id,
            repository_generation: 7,
            repository_root_device: i64::try_from(source_metadata.dev()).unwrap(),
            repository_root_inode: i64::try_from(source_metadata.ino()).unwrap(),
            backend: "git".to_string(),
            task_id,
            run_id,
            agent_id: "broker-agent".to_string(),
            generation: 3,
            workspace_slug: workspace_slug.clone(),
            source_root: canonical_source.to_string_lossy().into_owned(),
            target_root: published.to_string_lossy().into_owned(),
            repo_store: canonical_source.to_string_lossy().into_owned(),
            repo_store_device: i64::try_from(source_metadata.dev()).unwrap(),
            repo_store_inode: i64::try_from(source_metadata.ino()).unwrap(),
            git_target: None,
            git_target_device: None,
            git_target_inode: None,
        };
        let mut intent = crate::company_os::vcs_workspace_ledger::begin_vcs_workspace_intent(
            &pool,
            &intent_request,
        )
        .await
        .unwrap();
        crate::company_os::vcs_workspace_ledger::record_vcs_workspace_registry(
            &mut intent,
            &intent_request,
            &crate::company_os::vcs_workspace_ledger::JjWorkspaceRegistryRecord {
                name: workspace_slug.clone(),
                root: published.to_string_lossy().into_owned(),
                working_copy_commit_id: provision_response.vcs_commit_id().unwrap().to_string(),
            },
        )
        .await
        .unwrap();
        crate::company_os::vcs_workspace_ledger::complete_vcs_workspace_intent(
            &mut intent,
            &intent_request,
        )
        .await
        .unwrap();
        intent.commit().await.unwrap();

        let snapshot_id = Uuid::new_v4();
        let mut checkpoint = base.clone();
        checkpoint["request_id"] = json!(Uuid::new_v4());
        checkpoint["operation"] = json!({
            "kind": "checkpoint_rewind",
            "snapshot_id": snapshot_id,
            "phase_boundary": "execute"
        });
        let checkpoint_request = VcsBrokerRequest::from_json(checkpoint).unwrap();
        let checkpoint_authorization =
            authorize_broker_request(&pool, &checkpoint_request, verified_test_peer())
                .await
                .unwrap();
        let checkpoint_response = provisioner
            .provision(
                &pool,
                super::AuthorizedVcsBrokerEnvelope {
                    request: checkpoint_request,
                    authorization: checkpoint_authorization,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(published.join("payload.txt")).unwrap(),
            "before execute\n"
        );
        std::fs::write(published.join("payload.txt"), "failed execute\n").unwrap();

        let mut restore_json = base;
        restore_json["request_id"] = json!(Uuid::new_v4());
        restore_json["operation"] = json!({
            "kind": "restore_rewind",
            "snapshot_id": snapshot_id
        });
        let restore_request = VcsBrokerRequest::from_json(restore_json).unwrap();
        let restore_authorization =
            authorize_broker_request(&pool, &restore_request, verified_test_peer())
                .await
                .unwrap();
        let restore_response = provisioner
            .provision(
                &pool,
                super::AuthorizedVcsBrokerEnvelope {
                    request: restore_request,
                    authorization: restore_authorization,
                },
            )
            .await
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(published.join("payload.txt")).unwrap(),
            "before execute\n"
        );
        let point = crate::company_os::vcs_workspace_ledger::list_vcs_rewind_points(
            &pool, company_id, run_id,
        )
        .await
        .unwrap()
        .into_iter()
        .find(|point| point.snapshot_id == snapshot_id)
        .unwrap();
        assert_eq!(point.status, "restored");
        assert_eq!(point.restored_by.as_deref(), Some("vcs-broker"));
        assert_eq!(point.phase_boundary, "execute");
        assert_eq!(
            point.content_digest,
            checkpoint_response.content_digest().unwrap()
        );
        assert_eq!(
            point.content_digest,
            restore_response.content_digest().unwrap()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_socket_returns_a_redacted_error_when_pinned_backend_is_unavailable(
        pool: PgPool,
    ) {
        let source_parent = tempfile::tempdir().unwrap();
        let source = source_parent.path().join("source");
        std::fs::create_dir(&source).unwrap();
        run_fixture_git(&source, &["init", "--quiet"]);
        run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
        run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
        std::fs::write(source.join("payload.txt"), "never-published\n").unwrap();
        run_fixture_git(&source, &["add", "--", "payload.txt"]);
        run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
        let request = VcsBrokerRequest::from_json(
            issued_request_for_source_backend(
                &pool,
                "vcs-broker-missing-jj-response",
                &source,
                VcsBackendKind::Jujutsu,
            )
            .await,
        )
        .unwrap();
        let request_id = request.request_id;
        let vault_root = broker_vault_fixture();
        let vault_identity = std::fs::metadata(vault_root.path()).unwrap();
        let vault = VcsBrokerVault::open(
            vault_root.path(),
            vault_identity.uid(),
            vault_identity.gid(),
        )
        .unwrap();
        let git = vault
            .pin_executable(
                super::VcsBrokerExecutableKind::Git,
                actual_git_path(),
                &file_sha256(actual_git_path()),
            )
            .unwrap();
        let provisioner = super::VcsBrokerProvisioner::new(vault, git, None).unwrap();
        let socket_directory = broker_socket_directory();
        let socket_identity = std::fs::metadata(socket_directory.path()).unwrap();
        let socket = socket_directory.path().join("dispatch-error.sock");
        let peer_policy =
            VcsBrokerPeerPolicy::new(socket_identity.uid(), socket_identity.gid()).unwrap();
        let server = VcsBrokerServer::bind(
            &socket,
            socket_identity.uid(),
            socket_identity.gid(),
            peer_policy,
        )
        .unwrap();
        let server_pool = pool.clone();
        let serve = tokio::spawn(async move { server.serve_one(&server_pool, &provisioner).await });
        let client_socket = socket.clone();
        let client = tokio::task::spawn_blocking(move || {
            let mut client = VcsBrokerClient::connect(
                &client_socket,
                socket_identity.uid(),
                socket_identity.gid(),
            )
            .unwrap();
            client.send_request(&request).unwrap();
            client.read_response().unwrap()
        });

        let response = client.await.unwrap();
        let server_error = serve.await.unwrap().unwrap_err();

        assert!(server_error.contains("Jujutsu executable is not configured"));
        assert_eq!(response.request_id(), request_id);
        assert_eq!(response.error_class(), Some("backend_unavailable"));
        assert_eq!(response.workspace_slug(), None);
        assert_eq!(response.content_digest(), None);
        let wire = serde_json::to_string(&response).unwrap();
        assert!(!wire.contains(source.to_string_lossy().as_ref()));
        assert!(!wire.contains(&"a".repeat(64)));
    }

    fn broker_socket_directory() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o710)).unwrap();
        directory
    }

    #[test]
    fn broker_client_fails_closed_when_socket_is_unavailable() {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();

        let error = VcsBrokerClient::connect(
            &directory.path().join("missing.sock"),
            identity.uid(),
            identity.gid(),
        )
        .unwrap_err();

        assert!(error.contains("socket is unavailable"));
    }

    #[test]
    fn broker_client_rejects_a_symlinked_socket() {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let real_socket = directory.path().join("real.sock");
        let _listener = UnixListener::bind(&real_socket).unwrap();
        std::fs::set_permissions(&real_socket, std::fs::Permissions::from_mode(0o660)).unwrap();
        let linked_socket = directory.path().join("linked.sock");
        symlink(&real_socket, &linked_socket).unwrap();

        let error =
            VcsBrokerClient::connect(&linked_socket, identity.uid(), identity.gid()).unwrap_err();

        assert!(error.contains("non-symlink Unix socket"));
    }

    #[test]
    fn broker_client_verifies_the_server_identity() {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let socket = directory.path().join("broker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o660)).unwrap();
        let accept = std::thread::spawn(move || listener.accept().unwrap());

        let client = VcsBrokerClient::connect(&socket, identity.uid(), identity.gid()).unwrap();

        assert_eq!(client.verified_server().uid(), identity.uid());
        assert_eq!(client.verified_server().gid(), identity.gid());
        drop(client);
        accept.join().unwrap();
    }

    #[test]
    fn broker_client_sends_the_typed_request_as_one_bounded_frame() {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let socket = directory.path().join("broker-send.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o660)).unwrap();
        let receive = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _response = super::receive_one_shot_broker_stream(&stream).unwrap();
            let mut frame = String::new();
            BufReader::new(&mut stream).read_line(&mut frame).unwrap();
            let request =
                VcsBrokerRequest::from_json(serde_json::from_str(&frame).unwrap()).unwrap();
            super::write_broker_control_ack(&mut stream).unwrap();
            request
        });
        let request = VcsBrokerRequest::from_json(request_json()).unwrap();
        let expected_request_id = request.request_id;
        let mut client = VcsBrokerClient::connect(&socket, identity.uid(), identity.gid()).unwrap();

        client.send_request(&request).unwrap();

        drop(client);
        let received = receive.join().unwrap();
        assert_eq!(received.request_id, expected_request_id);
    }

    #[test]
    fn broker_client_reads_one_bounded_typed_success_response() {
        let (server_stream, client_stream) = UnixStream::pair().unwrap();
        let peer = verified_test_peer();
        let request_id = Uuid::new_v4();
        let expected_digest = "d".repeat(64);
        let expected_commit = "c".repeat(40);
        let response = super::VcsBrokerResponse::success_for_test(
            request_id,
            "workspace-safe-slug",
            &expected_digest,
            &expected_commit,
            None,
        );
        let write = std::thread::spawn(move || {
            let mut server_stream = server_stream;
            super::write_broker_response(&mut server_stream, &response).unwrap();
        });
        let (control_stream, _control_peer) = UnixStream::pair().unwrap();
        let mut client = VcsBrokerClient {
            control_stream,
            response_stream: Some(client_stream),
            request_handed_off: true,
            verified_server: peer,
        };

        let received = client.read_response().unwrap();

        assert_eq!(received.request_id(), request_id);
        assert_eq!(received.workspace_slug(), Some("workspace-safe-slug"));
        assert_eq!(received.content_digest(), Some(expected_digest.as_str()));
        assert_eq!(received.vcs_commit_id(), Some(expected_commit.as_str()));
        assert_eq!(received.vcs_change_id(), None);
        assert_eq!(received.error_class(), None);
        write.join().unwrap();
    }

    #[test]
    fn broker_client_response_timeout_override_remains_bounded() {
        let (client_stream, _server_stream) = UnixStream::pair().unwrap();
        let peer = verified_test_peer();
        let (control_stream, _control_peer) = UnixStream::pair().unwrap();
        let mut client = VcsBrokerClient {
            control_stream,
            response_stream: Some(client_stream),
            request_handed_off: true,
            verified_server: peer,
        };

        let zero = client
            .read_response_with_timeout(std::time::Duration::ZERO)
            .unwrap_err();
        let excessive = client
            .read_response_with_timeout(std::time::Duration::from_secs(181))
            .unwrap_err();

        assert!(zero.contains("outside the bounded range"));
        assert!(excessive.contains("outside the bounded range"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_service_receives_only_a_peer_and_capability_authorized_request(pool: PgPool) {
        let value = issued_request(&pool, "vcs-broker-service-authorized").await;
        let expected_request_id = value["request_id"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        let (mut server, mut client) = UnixStream::pair().unwrap();
        let process = std::fs::metadata(".").unwrap();
        let policy = VcsBrokerPeerPolicy::new(process.uid(), process.gid()).unwrap();
        let mut wire = serde_json::to_vec(&value).unwrap();
        wire.push(b'\n');
        client.write_all(&wire).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();

        let envelope = receive_authorized_broker_request(&pool, &mut server, &policy)
            .await
            .unwrap();

        assert_eq!(envelope.authorization().request_id(), expected_request_id);
        assert_eq!(envelope.request().request_id, expected_request_id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_authorization_uses_the_captured_peer_after_control_eof(pool: PgPool) {
        let value = issued_request(&pool, "vcs-broker-captured-peer").await;
        let expected_request_id = value["request_id"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        let (mut server, mut client) = UnixStream::pair().unwrap();
        let process = std::fs::metadata(".").unwrap();
        let policy = VcsBrokerPeerPolicy::new(process.uid(), process.gid()).unwrap();
        let captured_peer = verify_broker_peer(&server, &policy).unwrap();
        let mut wire = serde_json::to_vec(&value).unwrap();
        wire.push(b'\n');
        client.write_all(&wire).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        drop(client);

        let envelope =
            super::receive_authorized_broker_request_for_peer(&pool, &mut server, captured_peer)
                .await
                .unwrap();

        assert_eq!(envelope.authorization().request_id(), expected_request_id);
        assert_eq!(envelope.authorization().peer(), captured_peer);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_service_rejects_an_oversized_frame_before_authorization(pool: PgPool) {
        let (mut server, mut client) = UnixStream::pair().unwrap();
        let process = std::fs::metadata(".").unwrap();
        let policy = VcsBrokerPeerPolicy::new(process.uid(), process.gid()).unwrap();
        let writer = std::thread::spawn(move || {
            let _ = client.write_all(&vec![b'x'; 20 * 1024]);
            let _ = client.write_all(b"\n");
        });

        let error = receive_authorized_broker_request(&pool, &mut server, &policy)
            .await
            .unwrap_err();

        assert!(error.contains("frame exceeds"));
        drop(server);
        writer.join().unwrap();
    }

    #[test]
    fn broker_server_refuses_to_replace_a_stale_socket() {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let socket = directory.path().join("stale.sock");
        let _stale = UnixListener::bind(&socket).unwrap();
        let before = std::fs::symlink_metadata(&socket).unwrap();
        let peer_policy = VcsBrokerPeerPolicy::new(identity.uid(), identity.gid()).unwrap();

        let error = VcsBrokerServer::bind(&socket, identity.uid(), identity.gid(), peer_policy)
            .unwrap_err();

        let after = std::fs::symlink_metadata(&socket).unwrap();
        assert!(error.contains("already exists"));
        assert_eq!(before.ino(), after.ino());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_server_accepts_and_authorizes_one_client_frame(pool: PgPool) {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let socket = directory.path().join("server.sock");
        let peer_policy = VcsBrokerPeerPolicy::new(identity.uid(), identity.gid()).unwrap();
        let server =
            VcsBrokerServer::bind(&socket, identity.uid(), identity.gid(), peer_policy).unwrap();
        let request =
            VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-server-accept").await)
                .unwrap();
        let expected_request_id = request.request_id;
        let mut client = VcsBrokerClient::connect(&socket, identity.uid(), identity.gid()).unwrap();
        // send_request blocks until the broker control acknowledgement, which
        // accept_authorized emits, so the client must run concurrently.
        let sender = std::thread::spawn(move || client.send_request(&request).map(|_| client));

        let envelope = server.accept_authorized(&pool).await.unwrap();

        let client = sender.join().unwrap().unwrap();
        drop(client);
        assert_eq!(envelope.request().request_id, expected_request_id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_server_rejects_the_legacy_direct_request_transport(pool: PgPool) {
        let directory = broker_socket_directory();
        let identity = std::fs::metadata(directory.path()).unwrap();
        let socket = directory.path().join("legacy-direct.sock");
        let peer_policy = VcsBrokerPeerPolicy::new(identity.uid(), identity.gid()).unwrap();
        let server =
            VcsBrokerServer::bind(&socket, identity.uid(), identity.gid(), peer_policy).unwrap();
        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"{\"protocol_version\":1}\n").unwrap();

        let error = server.accept_authorized(&pool).await.unwrap_err();

        assert!(error.contains("direct request protocol is forbidden"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_admin_completed_proof_is_narrow_and_not_broker_read_authority(pool: PgPool) {
        let (owner, security_definer, volatility, definition): (String, bool, String, String) =
            sqlx::query_as(
                r#"SELECT owner.rolname, procedure.prosecdef,
                          procedure.provolatile::text,
                          pg_get_functiondef(procedure.oid)
                     FROM pg_proc procedure
                     JOIN pg_roles owner ON owner.oid=procedure.proowner
                    WHERE procedure.oid='company_vcs_broker_admin_completed_proof(uuid)'::regprocedure"#,
            )
            .fetch_one(&pool)
            .await
            .unwrap();
        let admin_can_execute: bool = sqlx::query_scalar(
            "SELECT has_function_privilege('hsm_admin','company_vcs_broker_admin_completed_proof(uuid)','EXECUTE')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let broker_can_execute: bool = sqlx::query_scalar(
            "SELECT has_function_privilege('hsm_vcs_broker','company_vcs_broker_admin_completed_proof(uuid)','EXECUTE')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(owner, "hsm_vcs_ledger_owner");
        assert!(security_definer);
        assert_eq!(volatility, "s");
        assert!(admin_can_execute);
        assert!(!broker_can_execute);
        assert!(definition.contains("p.state = 'completed'"));
        assert!(!definition.contains("capability_hash"));
        assert!(!definition.contains("source_root"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broker_login_is_locked_down_to_only_the_broker_role(pool: PgPool) {
        let attributes = sqlx::query_as::<_, (bool, bool, bool, bool, bool, bool, bool, i32)>(
            r#"SELECT rolcanlogin, rolinherit, rolsuper, rolcreatedb,
                      rolcreaterole, rolreplication, rolbypassrls, rolconnlimit
                 FROM pg_roles
                WHERE rolname = 'hsm_vcs_broker_login'"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let memberships = sqlx::query_as::<_, (bool, bool, bool, bool)>(
            r#"SELECT pg_has_role('hsm_vcs_broker_login', 'hsm_vcs_broker', 'SET'),
                      pg_has_role('hsm_vcs_broker_login', 'hsm_admin', 'SET'),
                      pg_has_role('hsm_vcs_broker_login', 'hsm_vcs_ledger_owner', 'SET'),
                      pg_has_role('hsm_vcs_broker_login', 'hsm_vcs_ledger_client', 'SET')"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(
            attributes,
            (true, false, false, false, false, false, false, 4)
        );
        assert_eq!(memberships, (true, false, false, false));
    }
}
