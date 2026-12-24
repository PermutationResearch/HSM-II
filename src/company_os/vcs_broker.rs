use crate::company_os::vcs_backend::VcsBackendKind;
use crate::company_os::vcs_workspace_ledger::{
    VcsRewindPhaseBoundary, VcsWorkspaceMutationCapability,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod atomic_rename;
mod authorization;
mod fs_safety;
mod reconciliation;

// Preserve the pre-extraction public paths for authorization types that appear
// in the signatures of the server and daemon runtime.
use authorization::send_one_shot_broker_stream;
pub use authorization::{
    authorize_broker_request, receive_one_shot_broker_stream, verify_broker_peer,
    AuthorizedVcsBrokerRequest, VcsBrokerPeerPolicy, VerifiedVcsBrokerPeer,
};
mod wire_protocol;
mod workspace_clone;

// Preserve the public recovery paths used by recovery-attestation consumers.
pub use reconciliation::{
    VcsBrokerRecoverablePublication, VcsBrokerRecoveryReport, VcsBrokerRecoverySession,
};

// Only four ledger entry points are still called from this file. The extraction
// is what revealed that: `transition_*`, `verify_prepared_*`,
// `verify_broker_publication_state`, `mark_*_commit_unverified` and
// `VcsBrokerPublicationTransition` turned out to have no caller outside
// `reconciliation.rs` at all. They stay unexported, which is the tighter
// boundary the file could not express while everything lived in one scope.
use reconciliation::{
    begin_broker_publication_ledger, complete_broker_publication_ledger,
    mark_broker_publication_reconciliation, record_broker_publication_published,
};
// Fault injection is a test-only affordance; importing it unconditionally made
// every release build carry an unused-import warning. The `*_with_fault`
// variants are how the ledger tests drive a crash between the filesystem commit
// and the database row — the gap the reconciliation module exists to survive.
#[cfg(test)]
use reconciliation::{
    begin_broker_publication_ledger_with_fault, complete_broker_publication_ledger_with_fault,
    record_broker_publication_published_with_fault, VcsBrokerLedgerFault,
};

// Private bindings also remain available to the `workspace_clone` descendant.
#[cfg(any(target_os = "linux", test))]
use fs_safety::copy_broker_content_tree_with;
use fs_safety::{
    copy_broker_content_tree, create_private_broker_directory, directory_entry_names, openat_file,
    readlinkat_path, sync_directory, validate_private_broker_directory,
    validate_relative_import_symlink, verify_opened_identity, BrokerContentBudget,
};

use wire_protocol::receive_broker_request_frame;
pub use wire_protocol::{
    VcsBrokerAuthorization, VcsBrokerOperation, VcsBrokerRequest, VcsBrokerResponse,
};
pub use workspace_clone::{
    clone_broker_content_tree_cow, deprovision_governed_workspace_clone,
    provision_governed_workspace_clone, VcsBrokerCloneReceipt, VcsBrokerCloneRequest,
    WorkspaceCloneBackend,
};
// The reconcile half of the clone lifecycle (bead `hsm-cow-workspace-isolation-y5x`,
// slices 8-10). Exported for the same reason provision/deprovision are: this is a
// private module, so a `pub fn` nobody outside can name is unreachable capability
// rather than API. Both are covered by the suite in `workspace_clone::tests`; what
// was missing was any way for a consumer to call them, which is what the acceptance
// clause "a clone can be diffed and reconciled through the broker" actually requires.
pub use workspace_clone::{
    apply_governed_workspace_clone_reconciliation, reconcile_governed_workspace_clone,
    reconcile_governed_workspace_clone_at_parent_digest, WorkspaceCloneApplyOutcome,
    WorkspaceCloneDiff,
};

const VCS_BROKER_PROTOCOL_VERSION: u16 = 2;
const VCS_BROKER_MAX_FRAME_BYTES: usize = 16 * 1024;
const VCS_BROKER_MAX_CONTENT_ENTRIES: usize = 100_000;
const VCS_BROKER_MAX_CONTENT_BYTES: u64 = 1024 * 1024 * 1024;
#[cfg(target_os = "macos")]
const VCS_BROKER_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const VCS_BROKER_RESPONSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);
#[cfg(target_os = "macos")]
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

    // Blocking I/O note (hsm-vcs-broker-hardening-followups-mdo item 2):
    // verify_broker_peer, receive_one_shot_broker_stream, the frame read, and
    // the ack/response writes are synchronous socket operations with their own
    // socket-level deadlines (fast getpeereid; recvmsg 30s; frame read 5s;
    // ack/response writes 5s each). They run on the tokio *blocking* pool via
    // spawn_blocking so a stalled or slow peer occupies one of the 32
    // admission slots but never pins an async worker thread; the accept
    // reactor and the sqlx authorization/provision futures keep fair
    // scheduling under internal load. The streams are moved into and back out
    // of each blocking phase, so the one-shot protocol's ordering and the
    // control connection's lifetime (held open until the response is written)
    // are unchanged.
    async fn serve_connection(
        &self,
        pool: &sqlx::PgPool,
        provisioner: &VcsBrokerProvisioner,
        control_stream: UnixStream,
    ) -> Result<(), String> {
        let peer_policy = self.peer_policy;
        let (mut control_stream, response_stream, peer, request) =
            tokio::task::spawn_blocking(move || -> Result<_, String> {
                let peer = verify_broker_peer(&control_stream, &peer_policy)?;
                let response_stream = receive_one_shot_broker_stream(&control_stream)?;
                let mut control_stream = control_stream;
                let request = receive_broker_request_frame(&mut control_stream)?;
                Ok((control_stream, response_stream, peer, request))
            })
            .await
            .map_err(|error| format!("VCS broker connection intake worker failed: {error}"))??;
        let authorization = authorize_broker_request(pool, &request, peer).await?;
        let envelope = AuthorizedVcsBrokerEnvelope {
            request,
            authorization,
        };
        let control_stream = tokio::task::spawn_blocking(move || -> Result<_, String> {
            write_broker_control_ack(&mut control_stream)?;
            Ok(control_stream)
        })
        .await
        .map_err(|error| format!("VCS broker acknowledgement worker failed: {error}"))??;
        let request_id = envelope.request.request_id;
        let provision_result = provisioner.provision(pool, envelope).await;
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            // Hold the control connection open until the response write
            // completes, matching the pre-refactor connection lifetime.
            let _control_stream = control_stream;
            let mut response_stream = response_stream;
            match provision_result {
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
                    write_broker_response(&mut response_stream, &response).map_err(
                        |write_error| {
                            format!(
                                "{error}; VCS broker sanitized error response failed: {write_error}"
                            )
                        },
                    )?;
                    Err(error)
                }
            }
        })
        .await
        .map_err(|error| format!("VCS broker response worker failed: {error}"))?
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
            VcsBrokerOperation::PublishWorkspaceReview => WireOperation {
                kind: "publish_workspace_review",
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
        self.read_response_with_timeout(VCS_BROKER_RESPONSE_TIMEOUT)
    }

    pub fn read_response_with_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> Result<VcsBrokerResponse, String> {
        if timeout.is_zero() || timeout > VCS_BROKER_RESPONSE_TIMEOUT {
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
    // The run report is per-invocation and dies with the daemon loop; the
    // counter is what survives to answer "is the broker refusing connections
    // right now". Emitted here rather than at the call sites so both the
    // success and failure arms are covered by construction.
    crate::control_loop_metrics::record(|m| m.observe_broker_connection(outcome.is_ok()));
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

/// The directory's metadata, once its change time is old enough that any later
/// change must get another one. Linux moves these times in steps of up to 10 ms,
/// so a swap right after the last change would otherwise look like no change.
fn settled_metadata(directory: &std::fs::File) -> std::io::Result<std::fs::Metadata> {
    const STEP: std::time::Duration = std::time::Duration::from_millis(20);
    for _ in 0..50 {
        let metadata = directory.metadata()?;
        let changed = std::time::UNIX_EPOCH
            + std::time::Duration::new(
                metadata.ctime().try_into().unwrap_or(0),
                metadata.ctime_nsec().try_into().unwrap_or(0),
            );
        match changed.elapsed() {
            Ok(age) if age < STEP => std::thread::sleep(STEP),
            _ => return Ok(metadata),
        }
    }
    Err(std::io::Error::other("it keeps changing"))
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
        let parent_before = settled_metadata(&parent_handle).map_err(|error| {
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
        // Filesystem calls run on the blocking pool rather than inline on this
        // async fn, matching the rationale documented on serve_connection for
        // keeping synchronous I/O off the tokio worker threads: this barrier
        // is gated behind a real (non-test-only) daemon config field and can
        // otherwise stall a worker thread for up to the 30s deadline below.
        let record_target = reached.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&record_target)
                .and_then(|file| file.sync_all())
        })
        .await
        .map_err(|error| format!("VCS broker acceptance barrier worker failed: {error}"))?
        .map_err(|error| format!("VCS broker acceptance barrier cannot be recorded: {error}"))?;
        let poll_target = release.clone();
        let released = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                if std::fs::symlink_metadata(&poll_target).is_ok() {
                    return true;
                }
                if std::time::Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
        .await
        .map_err(|error| format!("VCS broker acceptance barrier worker failed: {error}"))?;
        if !released {
            return Err(format!(
                "VCS broker acceptance barrier timed out at {phase}"
            ));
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
            VcsBrokerOperation::PublishWorkspaceReview => {
                self.publish_workspace_review(pool, envelope).await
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
        if envelope.authorization.request_id() != envelope.request.request_id {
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

    async fn publish_workspace_review(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerResponse, String> {
        if envelope.authorization.request_id() != envelope.request.request_id {
            return Err("VCS broker authorization does not match the request".to_string());
        }
        if envelope.request.authorization().backend != VcsBackendKind::Git {
            return Err(
                "VCS broker review materialization currently requires the pinned Git backend"
                    .to_string(),
            );
        }
        let _workspace_lock = acquire_broker_workspace_lock(pool, &envelope).await?;
        let authorization = envelope.request.authorization();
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
        let repository_generation =
            i64::try_from(authorization.repository_generation).map_err(|_| {
                "VCS broker repository generation exceeds the database range".to_string()
            })?;
        let workspace_generation =
            i64::try_from(authorization.workspace_generation).map_err(|_| {
                "VCS broker workspace generation exceeds the database range".to_string()
            })?;
        let mut transaction = pool
            .begin()
            .await
            .map_err(|error| format!("VCS broker review predecessor lookup failed: {error}"))?;
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *transaction)
            .await
            .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
        let previous: (Uuid, i64, i64, String, Option<String>) = sqlx::query_as(
            r#"SELECT request_id,successor_device,successor_inode,vcs_commit_id,vcs_change_id
                 FROM company_vcs_broker_resolve_review_predecessor(
                      $1,$2,$3,$4,$5,$6,$7,$8,'git',$9)"#,
        )
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(workspace_identity.slug())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker review predecessor lookup failed: {error}"))?
        .ok_or_else(|| {
            "VCS broker review requires a completed predecessor publication".to_string()
        })?;
        transaction.commit().await.map_err(|error| {
            format!("VCS broker review predecessor lookup was ambiguous: {error}")
        })?;
        if previous.4.is_some() {
            return Err("VCS broker Git predecessor carried a change ID".to_string());
        }
        let expected_device = u64::try_from(previous.1)
            .map_err(|_| "VCS broker review predecessor device is invalid".to_string())?;
        let expected_inode = u64::try_from(previous.2)
            .map_err(|_| "VCS broker review predecessor inode is invalid".to_string())?;
        let workspace = self.vault.stage_published_content_for_review(
            &envelope,
            expected_device,
            expected_inode,
        )?;
        let draft = match build_git_review_artifact_draft(
            pool,
            &self.git,
            &envelope,
            &workspace,
            previous.0,
            &previous.3,
        )
        .await
        {
            Ok(draft) => draft,
            Err(error) => {
                self.vault.remove_completed_stage(&workspace)?;
                return Err(error);
            }
        };
        crate::company_os::review_artifacts::validate_draft(&draft)?;
        let snapshot = VcsBrokerVerifiedSnapshot {
            backend: VcsBackendKind::Git,
            commit_id: previous.3,
            change_id: None,
        };
        let receipt = match publish_successor_content_for_review(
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
        let artifact_id = match crate::company_os::review_artifacts::record_review_artifact(
            pool,
            &authorization.capability_hash,
            &draft,
        )
        .await
        {
            Ok(id) => id,
            Err(error) => {
                mark_broker_publication_reconciliation(
                    pool,
                    &envelope,
                    "review_artifact_persistence_failed",
                )
                .await?;
                return Err(error);
            }
        };
        complete_broker_publication_ledger(pool, &envelope).await?;
        self.vault.remove_completed_stage(&workspace)?;
        VcsBrokerResponse::review_success(
            envelope.request.request_id,
            workspace_identity.slug(),
            receipt.content_digest(),
            receipt.vcs_commit_id(),
            receipt.vcs_change_id(),
            artifact_id,
        )
    }

    async fn checkpoint_rewind(
        &self,
        pool: &sqlx::PgPool,
        envelope: AuthorizedVcsBrokerEnvelope,
        snapshot_id: Uuid,
        phase_boundary: VcsRewindPhaseBoundary,
    ) -> Result<VcsBrokerResponse, String> {
        if envelope.authorization.request_id() != envelope.request.request_id {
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
        if envelope.authorization.request_id() != envelope.request.request_id {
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
        let publication = rename_broker_child(
            &rewind_directory,
            &prepared_name,
            &artifact_name,
            PublicationRename::Rewind,
        );
        if publication.is_err() {
            let _ = std::fs::remove_dir_all(&prepared_root);
        }
        publication?;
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

    /// Freeze the worker-visible publication into broker-private staging.
    /// Three matching digests (source before, frozen copy, source after) plus
    /// a stable directory identity make a concurrent or unreceipted late write
    /// fail closed before review evidence is derived.
    fn stage_published_content_for_review(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
        expected_device: u64,
        expected_inode: u64,
    ) -> Result<VcsBrokerPrivateWorkspace, String> {
        let paths = self.private_workspace_paths(envelope)?;
        validate_private_broker_directory(
            &paths.published_root,
            self.broker_uid,
            self.broker_gid,
            "review publication source",
        )?;
        let before = std::fs::symlink_metadata(&paths.published_root)
            .map_err(|error| format!("VCS broker review source is unavailable: {error}"))?;
        if before.dev() != expected_device || before.ino() != expected_inode {
            return Err("VCS broker review source identity drifted".to_string());
        }
        let before_digest = digest_broker_content_root(&paths.published_root)?;
        let workspace = self.prepare_private_workspace(envelope)?;
        let freeze_result = (|| {
            let mut budget = BrokerContentBudget::default();
            copy_broker_content_tree(
                &workspace.published_root,
                &workspace.published_root,
                &workspace.worktree_root,
                &mut budget,
            )?;
            sync_directory(&workspace.worktree_root)?;
            let frozen_digest = digest_broker_content_root(&workspace.worktree_root)?;
            let after_digest = digest_broker_content_root(&workspace.published_root)?;
            let after = std::fs::symlink_metadata(&workspace.published_root)
                .map_err(|error| format!("VCS broker review source recheck failed: {error}"))?;
            if before.dev() != after.dev()
                || before.ino() != after.ino()
                || before_digest != frozen_digest
                || before_digest != after_digest
            {
                return Err(
                    "VCS broker review source changed while it was being frozen".to_string()
                );
            }
            Ok(())
        })();
        if let Err(error) = freeze_result {
            let _ = self.remove_completed_stage(&workspace);
            return Err(error);
        }
        Ok(workspace)
    }

    fn private_workspace_paths(
        &self,
        envelope: &AuthorizedVcsBrokerEnvelope,
    ) -> Result<VcsBrokerPrivateWorkspace, String> {
        if envelope.authorization.request_id() != envelope.request.request_id {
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
        if std::fs::symlink_metadata(stage_root).is_ok() {
            return Err("VCS broker staging entry already exists".to_string());
        }
        let staging_entries = std::fs::read_dir(&self.staging)
            .map_err(|error| format!("VCS broker staging quota cannot be read: {error}"))?
            .count();
        if staging_entries >= VCS_BROKER_MAX_STAGING_ENTRIES {
            return Err("VCS broker staging quota is exhausted".to_string());
        }
        create_private_broker_directory(
            stage_root,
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
        rename_broker_child(
            &publication_directory,
            &prepared_name,
            &published_name,
            PublicationRename::Initial,
        )?;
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
        rename_broker_child(
            &publication_directory,
            &published_name,
            &prepared_name,
            PublicationRename::Successor,
        )?;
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
            rename_broker_child(
                &publication_directory,
                &published_name,
                &prepared_name,
                PublicationRename::Reconciliation,
            )?;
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
                    return Err(format!(
                        "VCS broker repository generation content drifted; a new generation is required (expected {}, observed {repository_digest})",
                        source.source_content_digest
                    ));
                }
                std::fs::remove_dir_all(&prepared).map_err(|error| {
                    format!("VCS broker duplicate import cleanup failed: {error}")
                })?;
                return Ok(());
            }
            // fd-relative rename via the repositories/ dirfd prevents TOCTOU
            // races where the path could be swapped between validation and
            // rename. open_broker_directory rejects symlinks and revalidates
            // dev/ino identity after open, matching every other pinned
            // directory in this file.
            let repositories_dir = open_broker_directory(&self.repositories, "repositories")?;
            let prepared_name =
                direct_child_c_string(&prepared, &self.repositories, "prepared import")?;
            let target_name = direct_child_c_string(
                &workspace.repository_root,
                &self.repositories,
                "import target",
            )?;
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

enum PublicationRename {
    Rewind,
    Initial,
    Successor,
    Reconciliation,
}

fn rename_broker_child(
    directory: &std::fs::File,
    source: &std::ffi::CStr,
    target: &std::ffi::CStr,
    operation: PublicationRename,
) -> Result<(), String> {
    let (result, context) = match operation {
        PublicationRename::Rewind => (
            atomic_rename::rename_direct_child_exclusive(directory, source, target),
            "rewind artifact publication",
        ),
        PublicationRename::Initial => (
            atomic_rename::rename_direct_child_exclusive(directory, source, target),
            "initial exclusive publication",
        ),
        PublicationRename::Successor => (
            atomic_rename::exchange_direct_children(directory, source, target),
            "successor atomic swap",
        ),
        PublicationRename::Reconciliation => (
            atomic_rename::exchange_direct_children(directory, source, target),
            "publication reconciliation swap",
        ),
    };
    result.map_err(|error| format!("VCS broker {context} failed: {error}"))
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
            // Since 0.48 the default parent is the closest immutable
            // ancestor, which can be the empty root commit.
            "-r",
            "@-",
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

#[cfg(not(target_os = "macos"))]
async fn run_pinned_jj_command(
    executable: &VcsBrokerPinnedExecutable,
    _: &VcsBrokerPrivateWorkspace,
    _: &Path,
    _: &Path,
    _: &[&str],
) -> Result<String, String> {
    executable.verify()?;
    Err("VCS broker command execution requires the configured macOS native sandbox".to_string())
}

#[cfg(target_os = "macos")]
async fn run_pinned_jj_command(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
    command_temp: &Path,
    git_snapshot_root: &Path,
    arguments: &[&str],
) -> Result<String, String> {
    executable.verify()?;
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

#[cfg(not(target_os = "macos"))]
async fn run_pinned_git_command(
    executable: &VcsBrokerPinnedExecutable,
    _: &VcsBrokerPrivateWorkspace,
    _: &Path,
    _: &Path,
    _: &Path,
    _: &[&str],
) -> Result<String, String> {
    executable.verify()?;
    Err("VCS broker command execution requires the configured macOS native sandbox".to_string())
}

#[cfg(target_os = "macos")]
async fn run_pinned_git_command(
    executable: &VcsBrokerPinnedExecutable,
    workspace: &VcsBrokerPrivateWorkspace,
    git_dir: &Path,
    index_file: &Path,
    command_temp: &Path,
    arguments: &[&str],
) -> Result<String, String> {
    executable.verify()?;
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
    let review_object_store = workspace.metadata_root.join("review-git-objects");
    if review_object_store.is_dir() {
        command
            .env("GIT_OBJECT_DIRECTORY", &review_object_store)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", git_dir.join("objects"));
    }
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

fn parse_broker_review_paths(output: &str) -> Result<Vec<String>, String> {
    if output.contains('\u{fffd}') || (!output.is_empty() && !output.ends_with('\0')) {
        return Err("VCS broker changed-path output is not exact UTF-8 NUL data".to_string());
    }
    output
        .split_terminator('\0')
        .map(|path| {
            if path.is_empty() {
                return Err("VCS broker changed-path output contains an empty path".to_string());
            }
            Ok(path.to_string())
        })
        .collect()
}

async fn resolve_review_edit_publish(
    pool: &sqlx::PgPool,
    capability: &VcsWorkspaceMutationCapability,
    company_id: Uuid,
    publication_request_id: Uuid,
    path: &str,
    file_digest: &str,
) -> Result<(String, u64, String), String> {
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker edit receipt lookup failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let row: Option<(String, i64, String)> = sqlx::query_as(
        r#"SELECT agent_id,lease_generation,lease_fence
             FROM company_vcs_broker_resolve_edit_publish($1,$2,$3,$4,$5)"#,
    )
    .bind(capability.as_str())
    .bind(company_id)
    .bind(publication_request_id)
    .bind(path)
    .bind(file_digest)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker edit receipt lookup failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker edit receipt lookup was ambiguous: {error}"))?;
    let (agent_id, generation, fence) =
        row.ok_or_else(|| format!("VCS broker review refused unreceipted final bytes for {path}"))?;
    let generation = u64::try_from(generation)
        .map_err(|_| "VCS broker edit receipt generation is invalid".to_string())?;
    Ok((agent_id, generation, fence))
}

async fn build_git_review_artifact_draft(
    pool: &sqlx::PgPool,
    executable: &VcsBrokerPinnedExecutable,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    predecessor_request_id: Uuid,
    head_id: &str,
) -> Result<crate::company_os::review_artifacts::ReviewArtifactDraft, String> {
    let authorization = envelope.request.authorization();
    if authorization.backend != VcsBackendKind::Git {
        return Err(
            "VCS broker review materialization currently requires the pinned Git backend"
                .to_string(),
        );
    }
    let git_dir = workspace.repository_root.join(".git");
    let command_temp = workspace.metadata_root.join("review-tmp");
    create_private_broker_directory(
        &command_temp,
        executable.broker_uid,
        executable.broker_gid,
        "review Git command temp",
    )?;
    let object_store = workspace.metadata_root.join("review-git-objects");
    create_private_broker_directory(
        &object_store,
        executable.broker_uid,
        executable.broker_gid,
        "review Git object store",
    )?;
    let index_file = workspace.metadata_root.join("review-git-index");
    let observed_head = run_pinned_git_command(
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
    if observed_head != head_id {
        return Err("VCS broker review repository HEAD drifted".to_string());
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
    run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &["add", "-A", "-f", "--", "."],
    )
    .await?;
    let changed_output = run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &[
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "HEAD",
            "--",
        ],
    )
    .await?;
    let changed_paths = parse_broker_review_paths(&changed_output)?;
    if changed_paths.is_empty() {
        return Err("VCS broker review requires at least one changed path".to_string());
    }
    let patch = run_pinned_git_command(
        executable,
        workspace,
        &git_dir,
        &index_file,
        &command_temp,
        &[
            "diff",
            "--cached",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "--no-renames",
            "HEAD",
            "--",
        ],
    )
    .await?;
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace_identity = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository.clone(),
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let snapshot = crate::company_os::vcs_backend::VcsSnapshot::new(
        VcsBackendKind::Git,
        repository,
        workspace_identity,
        head_id,
        None,
    )?;
    let changed_file_proof =
        crate::company_os::vcs_backend::ChangedFileProof::new(snapshot, &changed_paths)?;
    let mut files = Vec::with_capacity(changed_file_proof.paths.len());
    for path in &changed_file_proof.paths {
        let absolute = workspace.worktree_root.join(path);
        let (disposition, file_digest, anchor_len, line_anchors) =
            match crate::company_os::vcs_backend::read_pinned_bounded_bytes(
                &absolute,
                hsm_hashline::SnapshotPolicy::default().max_bytes as u64,
                &format!("VCS broker review file {path}"),
            )? {
                Some(bytes) => match hsm_hashline::take_snapshot(
                    path,
                    &bytes,
                    1,
                    "broker-review-shape-only",
                    &hsm_hashline::SnapshotPolicy::default(),
                ) {
                    Ok(snapshot) => (
                        crate::company_os::review_artifacts::ReviewFileDisposition::Text,
                        snapshot.file_digest,
                        snapshot.anchor_len,
                        snapshot.lines.into_iter().map(|line| line.anchor).collect(),
                    ),
                    Err(hsm_hashline::HashlineError::InvalidUtf8 { .. }) => (
                        crate::company_os::review_artifacts::ReviewFileDisposition::Binary,
                        hsm_hashline::file_digest(&bytes),
                        0,
                        Vec::new(),
                    ),
                    Err(error) => {
                        return Err(format!(
                            "VCS broker review file {path} exceeds Hashline bounds: {error}"
                        ));
                    }
                },
                None => (
                    crate::company_os::review_artifacts::ReviewFileDisposition::Deleted,
                    hsm_hashline::file_digest(&[]),
                    0,
                    Vec::new(),
                ),
            };
        let (file_lease_agent_id, file_lease_generation, lease_fence) =
            resolve_review_edit_publish(
                pool,
                &authorization.capability_hash,
                authorization.company_id,
                predecessor_request_id,
                path,
                &file_digest,
            )
            .await?;
        files.push(crate::company_os::review_artifacts::ReviewFileProof {
            path: path.clone(),
            file_lease_agent_id,
            disposition,
            file_digest,
            file_lease_generation,
            file_lease_fence_digest:
                crate::company_os::governed_diff_review::file_lease_fence_digest(&lease_fence),
            anchor_len,
            line_anchors,
        });
    }
    Ok(crate::company_os::review_artifacts::ReviewArtifactDraft {
        company_id: authorization.company_id,
        publication_request_id: envelope.request.request_id,
        patch,
        changed_file_proof,
        files,
    })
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
    if envelope.authorization.request_id() != envelope.request.request_id {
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
    if envelope.authorization.request_id() != envelope.request.request_id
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
    publish_successor_content_governed_inner(pool, vault, envelope, workspace, snapshot, true).await
}

async fn publish_successor_content_for_review(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
) -> Result<VcsBrokerPublicationReceipt, String> {
    publish_successor_content_governed_inner(pool, vault, envelope, workspace, snapshot, false)
        .await
}

async fn publish_successor_content_governed_inner(
    pool: &sqlx::PgPool,
    vault: &VcsBrokerVault,
    envelope: &AuthorizedVcsBrokerEnvelope,
    workspace: &VcsBrokerPrivateWorkspace,
    snapshot: &VcsBrokerVerifiedSnapshot,
    complete: bool,
) -> Result<VcsBrokerPublicationReceipt, String> {
    if envelope.authorization.request_id() != envelope.request.request_id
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
    if complete {
        complete_broker_publication_ledger(pool, envelope).await?;
    }
    Ok(receipt)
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
    if envelope.authorization.request_id() != envelope.request.request_id {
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
    let request = receive_broker_request_frame(stream)?;
    let authorization = authorize_broker_request(pool, &request, peer).await?;
    Ok(AuthorizedVcsBrokerEnvelope {
        request,
        authorization,
    })
}

#[cfg(test)]
#[path = "vcs_broker/tests.rs"]
mod tests;
