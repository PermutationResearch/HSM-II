//! One-shot trusted control process for the dedicated VCS broker.
//!
//! A trusted parent supplies one capability-bearing request on stdin and a
//! connected Unix response channel as stdout. The supervisor donates stdout
//! directly to the broker with SCM_RIGHTS; it never receives the response and
//! never copies capability material into argv, environment, files, or output.

use anyhow::{anyhow, Context};
use hyper_stigmergy::company_os::vcs_broker::{VcsBrokerClient, VcsBrokerRequest};
use std::io::Read;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

const MAX_REQUEST_BYTES: usize = 16 * 1024;

fn arguments() -> anyhow::Result<(PathBuf, u32, u32)> {
    let mut arguments = std::env::args_os();
    let _program = arguments.next();
    let socket = arguments.next().ok_or_else(|| {
        anyhow!("usage: hsm_vcs_broker_supervisor <socket> <broker-uid> <broker-gid>")
    })?;
    let broker_uid = arguments
        .next()
        .and_then(|value| value.into_string().ok())
        .ok_or_else(|| anyhow!("VCS broker UID is required"))?
        .parse::<u32>()
        .context("VCS broker UID is invalid")?;
    let broker_gid = arguments
        .next()
        .and_then(|value| value.into_string().ok())
        .ok_or_else(|| anyhow!("VCS broker GID is required"))?
        .parse::<u32>()
        .context("VCS broker GID is invalid")?;
    if arguments.next().is_some() {
        return Err(anyhow!(
            "usage: hsm_vcs_broker_supervisor <socket> <broker-uid> <broker-gid>"
        ));
    }
    let socket = PathBuf::from(socket);
    if !socket.is_absolute() {
        return Err(anyhow!("VCS broker socket path must be absolute"));
    }
    Ok((socket, broker_uid, broker_gid))
}

/// Overwrites `bytes` with zeroes in a way the optimizer cannot elide.
///
/// A plain `bytes.fill(0)` right before the buffer is dropped can legally be
/// removed by dead-store elimination, since nothing reads `bytes` again —
/// which defeats the "never copies capability material" intent of the caller.
/// Writing through a volatile pointer, followed by a compiler fence, cannot be
/// reordered or optimized away.
fn zeroize_in_place(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned `&mut u8` for the duration of
        // this write.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

struct ZeroizingRequestBuffer(Vec<u8>);

impl Drop for ZeroizingRequestBuffer {
    fn drop(&mut self) {
        zeroize_in_place(&mut self.0);
    }
}

fn connected_stdout() -> anyhow::Result<UnixStream> {
    let descriptor = unsafe { libc::dup(libc::STDOUT_FILENO as RawFd) };
    if descriptor < 0 {
        return Err(anyhow!(
            "VCS supervisor response descriptor duplication failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { UnixStream::from_raw_fd(descriptor) })
}

fn main() -> anyhow::Result<()> {
    let (socket, broker_uid, broker_gid) = arguments()?;
    let mut encoded = ZeroizingRequestBuffer(Vec::new());
    std::io::stdin()
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut encoded.0)
        .context("VCS supervisor request read failed")?;
    if encoded.0.is_empty() || encoded.0.len() > MAX_REQUEST_BYTES {
        return Err(anyhow!("VCS supervisor request size is invalid"));
    }
    let value = serde_json::from_slice(&encoded.0)
        .context("VCS supervisor request is invalid JSON")?;
    let request = VcsBrokerRequest::from_json(value).map_err(|error| anyhow!(error))?;

    let response_stream = connected_stdout()?;
    let mut client = VcsBrokerClient::connect(&socket, broker_uid, broker_gid)
        .map_err(|error| anyhow!(error))?;
    client
        .handoff_request(&request, &response_stream)
        .map_err(|error| anyhow!(error))?;
    Ok(())
}
