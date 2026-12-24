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

    let mut review = request_json();
    review["operation"] = json!({ "kind": "publish_workspace_review" });
    let review = VcsBrokerRequest::from_json(review).unwrap();
    assert!(matches!(
        review.operation(),
        VcsBrokerOperation::PublishWorkspaceReview
    ));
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

fn current_test_peer_identity() -> (u32, u32) {
    // Kernel peer credentials describe the caller, independently of the socket's group.
    unsafe { (libc::geteuid(), libc::getegid()) }
}

fn current_test_peer_policy() -> VcsBrokerPeerPolicy {
    let (uid, gid) = current_test_peer_identity();
    VcsBrokerPeerPolicy::new(uid, gid).unwrap()
}

#[test]
fn broker_accepts_only_the_configured_unix_peer_identity() {
    let (server, _client) = UnixStream::pair().unwrap();
    let process = current_test_peer_identity();
    let policy = VcsBrokerPeerPolicy::new(process.0, process.1).unwrap();

    let verified = verify_broker_peer(&server, &policy).unwrap();
    assert_eq!(verified.uid(), process.0);
    assert_eq!(verified.gid(), process.1);
    assert_eq!(verified.pid(), unsafe { libc::getpid() } as u32);
    #[cfg(target_os = "macos")]
    assert!(verified.pid_version() > 0);

    let wrong_uid = process.0.checked_add(1).unwrap();
    let wrong_policy = VcsBrokerPeerPolicy::new(wrong_uid, process.1).unwrap();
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

/// Shared with the `workspace_clone` child module's tests, which provision
/// clones inside the same governed vault layout.
fn align_fixture_owner_with_current_peer(path: &Path) {
    let (uid, gid) = current_test_peer_identity();
    std::os::unix::fs::chown(path, Some(uid), Some(gid))
        .expect("fixture owner matches the kernel peer identity");
}

pub(crate) fn broker_vault_fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    align_fixture_owner_with_current_peer(root.path());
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
    align_fixture_owner_with_current_peer(root.path());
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
        authorization: super::AuthorizedVcsBrokerRequest::forged_for_test(
            request_id,
            verified_test_peer(),
        ),
    }
}

fn authorized_jujutsu_envelope() -> super::AuthorizedVcsBrokerEnvelope {
    let mut value = request_json();
    value["authorization"]["backend"] = json!("jujutsu");
    let request = VcsBrokerRequest::from_json(value).unwrap();
    let request_id = request.request_id;
    super::AuthorizedVcsBrokerEnvelope {
        request,
        authorization: super::AuthorizedVcsBrokerRequest::forged_for_test(
            request_id,
            verified_test_peer(),
        ),
    }
}

fn authorized_envelope_with_request_id(request_id: Uuid) -> super::AuthorizedVcsBrokerEnvelope {
    let mut value = request_json();
    value["request_id"] = json!(request_id.to_string());
    let request = VcsBrokerRequest::from_json(value).unwrap();
    super::AuthorizedVcsBrokerEnvelope {
        request,
        authorization: super::AuthorizedVcsBrokerRequest::forged_for_test(
            request_id,
            verified_test_peer(),
        ),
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
    let error = VcsBrokerVault::open(linked.path(), identity.uid(), identity.gid()).unwrap_err();
    assert!(error.contains("non-symlink directory"));
}

#[test]
fn broker_daemon_config_rejects_group_or_world_readable_file() {
    let directory = broker_operator_fixture();
    let config_path = directory.path().join("broker.json");
    std::fs::write(&config_path, "{}\n").unwrap();
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let identity = std::fs::metadata(directory.path()).unwrap();

    let error = super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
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

    let error = super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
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

    let error = super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();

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

    let error = super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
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

    let error = super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid())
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
            std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();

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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
    let first_runtime = first_config.build_runtime().unwrap();
    let first_pinned_identity = std::fs::metadata(first_runtime.provisioner.git.path()).unwrap();
    drop(first_runtime);
    std::fs::remove_file(&socket_path).unwrap();
    std::fs::remove_file(&executable).unwrap();

    let restart_config =
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
    let first_runtime = first_config.build_runtime().unwrap();
    let stale_identity = std::fs::symlink_metadata(&socket_path).unwrap();
    drop(first_runtime);
    // A second name keeps the stale socket's inode number taken. Linux would
    // otherwise give the same number to the socket that replaces it.
    std::fs::hard_link(&socket_path, operator.path().join("stale-broker.sock")).unwrap();

    let restart_config =
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
    let restarted = restart_config.build_runtime().unwrap();

    let rebound_identity = std::fs::symlink_metadata(&socket_path).unwrap();
    assert!(rebound_identity.file_type().is_socket());
    assert_ne!(rebound_identity.ino(), stale_identity.ino());
    let client = VcsBrokerClient::connect(&socket_path, identity.uid(), identity.gid()).unwrap();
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
    let first_runtime = first_config.build_runtime().unwrap();
    let active_identity = std::fs::symlink_metadata(&socket_path).unwrap();
    let restart_config =
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();

    let error = restart_config.build_runtime().err().unwrap();

    let preserved = std::fs::symlink_metadata(&socket_path).unwrap();
    assert!(error.contains("active broker socket"));
    assert_eq!(preserved.dev(), active_identity.dev());
    assert_eq!(preserved.ino(), active_identity.ino());
    drop(first_runtime);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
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
                // Closing with unread malformed bytes can produce ECONNRESET on Linux.
                if let Err(error) = client.read_to_end(&mut response) {
                    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
                }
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
        super::VcsBrokerDaemonConfig::load(&config_path, identity.uid(), identity.gid()).unwrap();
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
        .publish_successor_content_with_fault(&second, super::VcsBrokerPublicationFault::AfterSwap)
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
        .publish_successor_content_with_fault(&second, super::VcsBrokerPublicationFault::BeforeSwap)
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
    let process = current_test_peer_identity();
    let policy = VcsBrokerPeerPolicy::new(process.0, process.1).unwrap();
    verify_broker_peer(&server, &policy).unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_publication_prepare_is_capability_scoped_and_durable(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-publication-prepare").await)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_startup_recovers_successor_crash_after_swap_before_ledger_publish(pool: PgPool) {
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_publication_prepare_rechecks_capability_after_authorization(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-publication-revoked").await)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_publication_ledger_records_published_then_completed(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-publication-complete").await)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    super::mark_broker_publication_reconciliation(&pool, &envelope, "post_swap_identity_ambiguous")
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_governed_successor_couples_ledger_and_filesystem_boundaries(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-governed-successor").await)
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

    let receipt =
        super::publish_successor_content_governed(&pool, &vault, &envelope, &workspace, &snapshot)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
    let workspace = vault.prepare_private_workspace(&envelope).unwrap();
    std::fs::write(workspace.worktree_root().join("version.txt"), "initial\n").unwrap();
    let snapshot = super::verified_git_snapshot_for_test(&"c".repeat(40));

    let receipt =
        super::publish_initial_content_governed(&pool, &vault, &envelope, &workspace, &snapshot)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_governed_initial_rejects_publication_parent_replacement(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-governed-parent-race").await)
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_rejects_a_foreign_capability_scope(pool: PgPool) {
    let mut value = issued_request(&pool, "vcs-broker-capability-foreign").await;
    value["authorization"]["agent_id"] = json!("foreign-agent");
    let request = VcsBrokerRequest::from_json(value).unwrap();

    let error = authorize_broker_request(&pool, &request, verified_test_peer())
        .await
        .unwrap_err();

    assert!(error.contains("invalid or expired"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_resolves_repository_source_only_from_authoritative_registration(pool: PgPool) {
    let request =
        VcsBrokerRequest::from_json(issued_request(&pool, "vcs-broker-source-authoritative").await)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();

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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
    let workspace = vault
        .prepare_private_workspace(&authorized_envelope())
        .unwrap();
    vault
        .import_repository_snapshot(&source_handle, &workspace)
        .unwrap();
    let imported_digest = super::digest_broker_content_root(workspace.repository_root()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
    let workspace = vault
        .prepare_private_workspace(&authorized_jujutsu_envelope())
        .unwrap();
    vault
        .import_repository_snapshot(&source_handle, &workspace)
        .unwrap();
    let imported_digest = super::digest_broker_content_root(workspace.repository_root()).unwrap();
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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
        std::fs::read_to_string(published_parent.join(workspace_slug).join("payload.txt")).unwrap(),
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let first_authorization = authorize_broker_request(&pool, &first_request, verified_test_peer())
        .await
        .unwrap();
    let first_envelope = super::AuthorizedVcsBrokerEnvelope {
        request: first_request,
        authorization: first_authorization,
    };
    let vault_root = broker_vault_fixture();
    let identity = std::fs::metadata(vault_root.path()).unwrap();
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let vault = VcsBrokerVault::open(vault_root.path(), identity.uid(), identity.gid()).unwrap();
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let peer_policy = current_test_peer_policy();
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
        let mut client =
            VcsBrokerClient::connect(&client_socket, socket_identity.uid(), socket_identity.gid())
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

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_materializes_receipted_worker_edit_into_review_artifact(pool: PgPool) {
    let source_parent = tempfile::tempdir().unwrap();
    let source = source_parent.path().join("source");
    std::fs::create_dir(&source).unwrap();
    run_fixture_git(&source, &["init", "--quiet"]);
    run_fixture_git(&source, &["config", "user.email", "broker@example.invalid"]);
    run_fixture_git(&source, &["config", "user.name", "Broker Fixture"]);
    std::fs::write(source.join("payload.txt"), "before\n").unwrap();
    run_fixture_git(&source, &["add", "--", "payload.txt"]);
    run_fixture_git(&source, &["commit", "--quiet", "-m", "fixture"]);
    let mut request_json =
        issued_request_for_source(&pool, "vcs-broker-review-artifact", &source).await;
    let company_id: Uuid =
        serde_json::from_value(request_json["authorization"]["company_id"].clone()).unwrap();
    let task_id: Uuid =
        serde_json::from_value(request_json["authorization"]["task_id"].clone()).unwrap();
    let run_id: Uuid =
        serde_json::from_value(request_json["authorization"]["run_id"].clone()).unwrap();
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

    let provision_request = VcsBrokerRequest::from_json(request_json.clone()).unwrap();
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
    let published = published_parent.join(provision_response.workspace_slug().unwrap());
    let expected_file_digest = hsm_hashline::file_digest(b"before\n");
    crate::company_os::workspace_hashline::governed_write_for_run(
        &pool,
        &published,
        company_id,
        Some(task_id),
        Some(run_id),
        "rlm_repl",
        "payload.txt",
        "after\n",
        Some(&expected_file_digest),
    )
    .await
    .unwrap();

    request_json["request_id"] = json!(Uuid::new_v4());
    request_json["operation"] = json!({ "kind": "publish_workspace_review" });
    let review_request = VcsBrokerRequest::from_json(request_json).unwrap();
    let review_authorization =
        authorize_broker_request(&pool, &review_request, verified_test_peer())
            .await
            .unwrap();
    let review_response = provisioner
        .provision(
            &pool,
            super::AuthorizedVcsBrokerEnvelope {
                request: review_request,
                authorization: review_authorization,
            },
        )
        .await
        .unwrap();
    let artifact_id = review_response
        .review_artifact_id()
        .expect("review operation returns the durable artifact identity");
    let artifact: (String, String, String) = sqlx::query_as(
        r#"SELECT patch,patch_digest,changed_file_proof->>'paths'
                 FROM company_vcs_review_artifacts
                WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(artifact_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(artifact.0.contains("-before"));
    assert!(artifact.0.contains("+after"));
    assert_eq!(artifact.1.len(), 64);
    assert_eq!(artifact.2, "[\"payload.txt\"]");
    let state: String = sqlx::query_scalar(
        "SELECT state FROM company_vcs_broker_publications WHERE company_id=$1 AND request_id=$2",
    )
    .bind(company_id)
    .bind(review_response.request_id())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "completed");
    assert_eq!(
        std::fs::read_to_string(published.join("payload.txt")).unwrap(),
        "after\n"
    );
}

#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS sandbox-exec")]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let task_id: Uuid = serde_json::from_value(base["authorization"]["task_id"].clone()).unwrap();
    let run_id: Uuid = serde_json::from_value(base["authorization"]["run_id"].clone()).unwrap();
    let capability =
        crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability::from_bearer_hash(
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
    let mut intent =
        crate::company_os::vcs_workspace_ledger::begin_vcs_workspace_intent(&pool, &intent_request)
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
    let point =
        crate::company_os::vcs_workspace_ledger::list_vcs_rewind_points(&pool, company_id, run_id)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_socket_returns_a_redacted_error_when_pinned_backend_is_unavailable(pool: PgPool) {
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
    let peer_policy = current_test_peer_policy();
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
        let mut client =
            VcsBrokerClient::connect(&client_socket, socket_identity.uid(), socket_identity.gid())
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
    align_fixture_owner_with_current_peer(directory.path());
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
        let request = VcsBrokerRequest::from_json(serde_json::from_str(&frame).unwrap()).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_service_receives_only_a_peer_and_capability_authorized_request(pool: PgPool) {
    let value = issued_request(&pool, "vcs-broker-service-authorized").await;
    let expected_request_id = value["request_id"]
        .as_str()
        .unwrap()
        .parse::<Uuid>()
        .unwrap();
    let (mut server, mut client) = UnixStream::pair().unwrap();
    let process = current_test_peer_identity();
    let policy = VcsBrokerPeerPolicy::new(process.0, process.1).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_authorization_uses_the_captured_peer_after_control_eof(pool: PgPool) {
    let value = issued_request(&pool, "vcs-broker-captured-peer").await;
    let expected_request_id = value["request_id"]
        .as_str()
        .unwrap()
        .parse::<Uuid>()
        .unwrap();
    let (mut server, mut client) = UnixStream::pair().unwrap();
    let process = current_test_peer_identity();
    let policy = VcsBrokerPeerPolicy::new(process.0, process.1).unwrap();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_service_rejects_an_oversized_frame_before_authorization(pool: PgPool) {
    let (mut server, mut client) = UnixStream::pair().unwrap();
    let process = current_test_peer_identity();
    let policy = VcsBrokerPeerPolicy::new(process.0, process.1).unwrap();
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
    let peer_policy = current_test_peer_policy();

    let error =
        VcsBrokerServer::bind(&socket, identity.uid(), identity.gid(), peer_policy).unwrap_err();

    let after = std::fs::symlink_metadata(&socket).unwrap();
    assert!(error.contains("already exists"));
    assert_eq!(before.ino(), after.ino());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_server_accepts_and_authorizes_one_client_frame(pool: PgPool) {
    let directory = broker_socket_directory();
    let identity = std::fs::metadata(directory.path()).unwrap();
    let socket = directory.path().join("server.sock");
    let peer_policy = current_test_peer_policy();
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broker_server_rejects_the_legacy_direct_request_transport(pool: PgPool) {
    let directory = broker_socket_directory();
    let identity = std::fs::metadata(directory.path()).unwrap();
    let socket = directory.path().join("legacy-direct.sock");
    let peer_policy = current_test_peer_policy();
    let server =
        VcsBrokerServer::bind(&socket, identity.uid(), identity.gid(), peer_policy).unwrap();
    let mut client = UnixStream::connect(&socket).unwrap();
    client.write_all(b"{\"protocol_version\":1}\n").unwrap();

    let error = server.accept_authorized(&pool).await.unwrap_err();

    assert!(error.contains("direct request protocol is forbidden"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
