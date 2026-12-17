//! Peer authorization and privileged descriptor handoff.
//!
//! WHAT THIS DECIDES. Whether the process on the other end of the broker socket
//! is allowed to ask for anything at all, and — once it is — how a single file
//! descriptor is handed across that boundary without widening it.
//!
//! WHY IT IS SEPARATE. This is the broker's actual trust boundary. Everything
//! else in `vcs_broker.rs` runs *after* the answer here is yes, so the code that
//! produces that answer should be readable without the 10k lines that depend on
//! it. Extracted from `vcs_broker.rs` on 2026-08-07 (bead `hsm-th1.2`).
//!
//! IDENTITY COMES FROM THE KERNEL, NEVER THE PEER. `unix_peer_identity` reads
//! the credentials the kernel attached to the socket (`LOCAL_PEERCRED` on the
//! BSD/macOS family, `SO_PEERCRED` on Linux). Nothing the client sends in a
//! frame contributes to who it is — a claimed uid in a request body is data, not
//! identity. The two implementations are `cfg`-selected and must stay
//! behaviourally identical; the BSD path cannot populate `pid`, which is why
//! `pid_version` exists and why policy matches on uid/gid only.
//!
//! ONE-SHOT DESCRIPTORS. `receive_one_shot_broker_stream` accepts exactly one
//! descriptor over `SCM_RIGHTS` and closes any extras the sender attached. A
//! sender that passes several is either confused or probing; keeping only the
//! first and leaking the rest would hand the broker's process table to whoever
//! asked.

use super::*;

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

// msg_controllen is size_t on Linux and socklen_t on BSD platforms.
fn control_buffer_len<T: TryFrom<usize>>(bytes: usize) -> Result<T, String> {
    T::try_from(bytes).map_err(|_| "VCS broker control handoff buffer is too large".to_string())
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
    message.msg_controllen = control_buffer_len(control_len)?;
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
                if !bytes.is_multiple_of(std::mem::size_of::<libc::c_int>()) {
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

pub(super) fn send_one_shot_broker_stream(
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
    message.msg_controllen = control_buffer_len(control_len)?;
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

pub(super) fn close_raw_descriptors(descriptors: &[RawFd]) {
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
    /// Build an authorization token WITHOUT going through `authorize_broker_request`.
    ///
    /// This type is a capability: holding one is the proof that a peer was
    /// checked against the policy, which is why its fields are private and
    /// `authorize_broker_request` is its only production constructor. Test
    /// fixtures still need envelopes, so this exists — named to make the bypass
    /// impossible to use by accident and impossible to miss in review. It is
    /// `cfg(test)`-gated, so no production path can reach it at all.
    #[cfg(test)]
    pub(super) fn forged_for_test(request_id: Uuid, peer: VerifiedVcsBrokerPeer) -> Self {
        Self { request_id, peer }
    }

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

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
pub(super) fn unix_peer_identity(stream: &UnixStream) -> Result<VerifiedVcsBrokerPeer, String> {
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
pub(super) fn unix_peer_identity(stream: &UnixStream) -> Result<VerifiedVcsBrokerPeer, String> {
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
