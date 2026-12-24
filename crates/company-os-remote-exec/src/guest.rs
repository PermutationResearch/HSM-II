//! The exec server as a microVM's init process.
//!
//! The guest holds this binary, the memory projection, and nothing else: no
//! shell, no packages, no network card. See [`crate::vibemon`] for the host
//! side.

use crate::http;
use crate::serial::{self, PORT_NAME, READY_MARKER};
use crate::server::{After, Server, MAX_ARTIFACT_BYTES};
use anyhow::{bail, Context, Result};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const PORTS: &str = "/sys/class/virtio-ports";
const PORT_TIMEOUT: Duration = Duration::from_secs(10);

/// Mount the kernel filesystems the server and its commands rely on.
pub fn mount_kernel_filesystems() -> Result<()> {
    mount("devtmpfs", "devtmpfs", Path::new("/dev"))?;
    mount("proc", "proc", Path::new("/proc"))?;
    mount("sysfs", "sysfs", Path::new("/sys"))
}

/// Mount the host's shared checkout. Whether it is writable is the host's
/// decision, enforced outside the guest.
pub fn mount_shared(tag: &str, target: &Path) -> Result<()> {
    mount(tag, "virtiofs", target)
}

fn mount(source: &str, kind: &str, target: &Path) -> Result<()> {
    let source = CString::new(source)?;
    let kind = CString::new(kind)?;
    let path = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: the strings are NUL-terminated and outlive the call; none of
    // these filesystems is given mount data.
    let status = unsafe {
        libc::mount(
            source.as_ptr(),
            path.as_ptr(),
            kind.as_ptr(),
            libc::MS_NOSUID,
            std::ptr::null(),
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("mount {}", target.display()));
    }
    Ok(())
}

/// Answer the host's requests until it asks for shutdown, then stay idle so
/// the host can still read that last answer; it destroys the VM next.
pub fn serve(server: &Server) -> Result<()> {
    let port = open_port()?;
    (&port).write_all(&READY_MARKER)?;
    let mut requests = BufReader::new(&port);
    loop {
        let (unix_millis, request) =
            serial::read_request(&mut requests, MAX_ARTIFACT_BYTES + http::MAX_HEADER_BYTES)?;
        set_clock(unix_millis)?;
        if request.is_empty() {
            serial::write_frame(&port, &[])?;
            continue;
        }
        let (response, after) = server.answer(&mut request.as_slice());
        let mut bytes = Vec::new();
        http::write_response(&mut bytes, &response)?;
        serial::write_frame(&port, &bytes)?;
        reap_orphans();
        if after == After::Exit {
            loop {
                thread::park();
            }
        }
    }
}

fn open_port() -> Result<File> {
    let deadline = Instant::now() + PORT_TIMEOUT;
    loop {
        if let Some(device) = find_port() {
            return OpenOptions::new()
                .read(true)
                .write(true)
                .open(&device)
                .with_context(|| format!("open {}", device.display()));
        }
        if Instant::now() >= deadline {
            bail!("no virtio-console port named {PORT_NAME}");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn find_port() -> Option<PathBuf> {
    fs::read_dir(PORTS).ok()?.flatten().find_map(|entry| {
        let name = fs::read_to_string(entry.path().join("name")).ok()?;
        (name.trim_end() == PORT_NAME).then(|| Path::new("/dev").join(entry.file_name()))
    })
}

fn set_clock(unix_millis: u64) -> Result<()> {
    let now = libc::timespec {
        tv_sec: (unix_millis / 1000) as _,
        tv_nsec: ((unix_millis % 1000) * 1_000_000) as _,
    };
    // SAFETY: `now` is a valid timespec for the duration of the call.
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &now) } != 0 {
        return Err(io::Error::last_os_error()).context("set guest clock");
    }
    Ok(())
}

/// Init inherits every orphan. No command is running here, so this cannot
/// steal an exit status the server is waiting for.
fn reap_orphans() {
    // SAFETY: a null status pointer is allowed; WNOHANG never blocks.
    while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
}
