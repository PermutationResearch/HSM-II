//! Pseudoterminal for interactive harness sessions (Unix only).
//!
//! Ported from the platform's `src/company_os/attended_session.rs`, whose
//! comments record the findings this follows: never set the controlling
//! terminal through `pre_exec` (it hangs the spawn); keep one slave descriptor
//! open so the master outlives the child and the tail of its output survives;
//! set the window size only after a slave has been opened, or macOS answers
//! `ENOTTY`. The cost, as there: the child gets no `SIGINT` from `^C` and no
//! `SIGWINCH` on resize. `isatty()` is true and terminal UIs render.

use std::{
    ffi::CStr,
    fs::OpenOptions,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

pub struct Pty {
    master: OwnedFd,
    /// Held for the session's lifetime so the master never reports `EIO`
    /// after the child exits; child exit is observed by waiting on the
    /// process, not by reading to end.
    _slave: OwnedFd,
    slave_path: PathBuf,
}

/// `ptsname` returns a pointer into static storage; serialize the call so two
/// concurrent launches cannot read each other's device name.
fn ptsname_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn errno(step: &str) -> String {
    format!("{step}: {}", io::Error::last_os_error())
}

impl Pty {
    pub fn open(rows: u16, cols: u16) -> Result<Self, String> {
        // SAFETY: no pointer arguments; returns a fresh descriptor or -1.
        let raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
        if raw == -1 {
            return Err(errno("allocate pty"));
        }
        // SAFETY: `raw` is a fresh descriptor owned only by us; wrapping it
        // first means every early return below closes it.
        let master = unsafe { OwnedFd::from_raw_fd(raw) };
        // SAFETY: `master` is an open pty master.
        if unsafe { libc::grantpt(master.as_raw_fd()) } == -1 {
            return Err(errno("grant pty"));
        }
        // SAFETY: as above.
        if unsafe { libc::unlockpt(master.as_raw_fd()) } == -1 {
            return Err(errno("unlock pty"));
        }
        let slave_path = {
            let _guard = ptsname_lock()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // SAFETY: `master` is an open, unlocked pty master. The pointer
            // aliases static storage, which is why the lock spans the copy.
            let name = unsafe { libc::ptsname(master.as_raw_fd()) };
            if name.is_null() {
                return Err(errno("name pty slave"));
            }
            // SAFETY: `ptsname` returns a NUL-terminated string.
            PathBuf::from(
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let slave = open_slave_device(&slave_path)?;
        let pty = Self {
            master,
            _slave: slave,
            slave_path,
        };
        pty.resize(rows, cols)?;
        pty.set_nonblocking()?;
        Ok(pty)
    }

    pub fn open_slave(&self) -> Result<OwnedFd, String> {
        open_slave_device(&self.slave_path)
    }

    pub fn resize(&self, rows: u16, cols: u16) -> Result<(), String> {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `size` is a valid `winsize` for the duration of the call.
        if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) } == -1 {
            return Err(errno("set pty window size"));
        }
        Ok(())
    }

    fn set_nonblocking(&self) -> Result<(), String> {
        let fd = self.master.as_raw_fd();
        // SAFETY: `fd` is open; `F_GETFL` takes no pointer.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags == -1 {
            return Err(errno("read pty flags"));
        }
        // SAFETY: as above.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
            return Err(errno("set pty non-blocking"));
        }
        Ok(())
    }

    /// Waits up to `timeout` for output. `Ok(false)` means nothing arrived.
    pub fn wait_readable(&self, timeout: Duration) -> Result<bool, String> {
        let mut fds = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: `fds` is a valid array of exactly one `pollfd`.
        let rc = unsafe { libc::poll(&mut fds, 1, millis) };
        if rc == -1 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(format!("poll pty: {error}"));
        }
        Ok(rc > 0)
    }

    /// Non-blocking read. `Ok(None)` means no data is available right now;
    /// `Ok(Some(0))` means the terminal is closed.
    pub fn read(&self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        // SAFETY: `buf` is valid for writes of `buf.len()` bytes.
        let n = unsafe { libc::read(self.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(Some(n as usize));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EAGAIN) | Some(libc::EINTR) => Ok(None),
            Some(libc::EIO) => Ok(Some(0)),
            _ => Err(format!("read pty: {error}")),
        }
    }

    /// Delivers operator keystrokes to the child.
    pub fn write_all(&self, mut bytes: &[u8]) -> Result<(), String> {
        while !bytes.is_empty() {
            // SAFETY: `bytes` is valid for reads of `bytes.len()` bytes.
            let n =
                unsafe { libc::write(self.master.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
            if n >= 0 {
                bytes = &bytes[n as usize..];
                continue;
            }
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EAGAIN) | Some(libc::EINTR) => {
                    let mut fds = libc::pollfd {
                        fd: self.master.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: valid single `pollfd`; a timeout just retries.
                    unsafe { libc::poll(&mut fds, 1, 1000) };
                }
                _ => return Err(format!("write pty: {error}")),
            }
        }
        Ok(())
    }
}

fn open_slave_device(path: &Path) -> Result<OwnedFd, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(path)
        .map_err(|error| format!("open pty slave {}: {error}", path.display()))?;
    Ok(OwnedFd::from(file))
}
