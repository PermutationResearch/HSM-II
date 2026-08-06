//! Attended sessions: a vendor CLI on a real pseudoterminal, watched live.
//!
//! This is the tier that exists because some work is genuinely interactive. The
//! governed lanes drive a CLI headlessly and read a frame protocol off its
//! stdout; that is the right shape for unattended work and the wrong shape for
//! an operator who wants to watch a CLI think and take the keyboard when it
//! goes wrong. A pseudoterminal is what makes the second case possible: the CLI
//! sees `isatty()`, renders its real interface, and a human can type into it.
//!
//! # What a pty costs, stated plainly
//!
//! Everything the governed lanes gain from pipes is lost here. A pty merges
//! stderr into stdout, applies a line discipline, and translates carriage
//! returns — so no frame protocol can survive on it, and therefore no per-tool
//! governance can either. The CLI's native editors and shell run unmediated.
//!
//! What remains is [`super::coding_worker_runtime::Containment::AttendedPty`]:
//! the session writes only inside a copy-on-write clone, and the diff of that
//! clone is reviewed before anything reaches the workspace. The guarantee is
//! "cannot escape the clone", not "cannot do harm inside it".
//!
//! # Why not a pty crate
//!
//! The allocation below is the whole of what a pty crate would provide — four
//! POSIX calls and an ioctl. `libc` is already a direct dependency, so this
//! adds no crate, no lockfile churn, and no build cost.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// An allocated pseudoterminal pair.
///
/// # The device name is a lease, not a fact
///
/// A pty device number is reclaimed by the kernel as soon as its master is
/// closed, and the next allocation reuses it. So [`Pty::slave_path`] identifies
/// this session **only while this value is alive**.
///
/// That matters beyond hygiene: the sandbox profile grants write access to that
/// exact device by name. Dropping the `Pty` between building the profile and
/// spawning the child would produce a profile naming a terminal another session
/// may by then own. Hold the `Pty` across profile construction, spawn, and the
/// whole life of the child.
pub struct Pty {
    /// The side this process owns: reading it yields the session's output,
    /// writing it delivers operator keystrokes.
    master: OwnedFd,
    /// A slave descriptor retained for the session's lifetime.
    ///
    /// Two reasons, both load-bearing:
    ///
    /// 1. macOS refuses `TIOCSWINSZ` on a master whose slave has never been
    ///    opened — the pty is not fully instantiated until then, and the ioctl
    ///    fails with `ENOTTY`.
    /// 2. When the last slave descriptor closes, reads on the master fail with
    ///    `EIO`. If the only slaves were the child's, then the instant the
    ///    child exited the master would break — losing whatever it wrote just
    ///    before exiting, which is exactly the output an operator most wants.
    ///    Holding one open means the master stays readable, so the tail of a
    ///    finished session survives for whoever attaches next.
    ///
    /// The cost is that the master never reports EOF, so child exit must be
    /// observed by waiting on the process rather than by reading to end.
    _slave: OwnedFd,
    /// The device the child opens as its terminal. Named in the sandbox
    /// profile as the session's single writable device.
    slave_path: PathBuf,
}

impl Pty {
    #[must_use]
    pub fn slave_path(&self) -> &Path {
        &self.slave_path
    }

    #[must_use]
    pub fn master_fd(&self) -> i32 {
        self.master.as_raw_fd()
    }

    /// Tell the child its window changed.
    ///
    /// A TUI that never receives this renders at whatever size it assumed at
    /// startup and progressively corrupts as the viewer's terminal differs —
    /// which looks like a rendering bug in the CLI rather than a missing ioctl
    /// here.
    ///
    /// # Errors
    ///
    /// Returns the `errno` description when the ioctl fails.
    pub fn resize(&self, rows: u16, cols: u16) -> Result<(), String> {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `master` is an open pty master for the lifetime of `self`,
        // and `size` is a correctly-shaped `winsize` living across the call.
        let rc = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        if rc == -1 {
            return Err(format!(
                "could not resize pty: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// Open the slave device.
    ///
    /// Called once per standard stream the child needs. Opened in the parent
    /// rather than after fork so a failure is an ordinary error return instead
    /// of something that has to be reported across a fork.
    ///
    /// # Errors
    ///
    /// Returns the `errno` description when the device cannot be opened.
    pub fn open_slave(&self) -> Result<OwnedFd, String> {
        open_slave_device(&self.slave_path)
    }
}

/// `ptsname` returns a pointer into static storage, so two concurrent
/// allocations can read each other's device name — which would hand one
/// session's terminal to another. macOS has no portable `ptsname_r`, so the
/// call is serialized here instead.
fn ptsname_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Allocate a pseudoterminal pair.
///
/// # Errors
///
/// Returns the failing step and its `errno`.
pub fn open_pty() -> Result<Pty, String> {
    // SAFETY: no arguments to invalidate; returns a new fd or -1.
    let master_raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    if master_raw == -1 {
        return Err(format!(
            "could not allocate a pty: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `master_raw` is a fresh, exclusively-owned descriptor. Wrapped
    // immediately so every early return below closes it.
    let master = unsafe { OwnedFd::from_raw_fd(master_raw) };

    // SAFETY: `master` is an open pty master.
    if unsafe { libc::grantpt(master.as_raw_fd()) } == -1 {
        return Err(format!(
            "could not grant pty permissions: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: as above.
    if unsafe { libc::unlockpt(master.as_raw_fd()) } == -1 {
        return Err(format!(
            "could not unlock pty: {}",
            std::io::Error::last_os_error()
        ));
    }

    let slave_path = {
        let _guard = ptsname_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: `master` is an open, unlocked pty master. The returned
        // pointer aliases static storage, which is why the lock is held across
        // both the call and the copy out of it.
        let name = unsafe { libc::ptsname(master.as_raw_fd()) };
        if name.is_null() {
            return Err(format!(
                "could not resolve the pty slave name: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: `ptsname` returned non-null, so it points at a NUL-terminated
        // string valid until the next call — which the lock excludes.
        let bytes = unsafe { std::ffi::CStr::from_ptr(name) }.to_bytes();
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    };

    // The sandbox profile grants exactly this device, so a name that is not a
    // device would silently widen the write grant to an ordinary file. The
    // profile builder refuses that too; refusing here as well means the bad
    // value never reaches profile construction.
    if !slave_path.starts_with("/dev/") {
        return Err(format!(
            "pty slave resolved outside /dev: {}",
            slave_path.display()
        ));
    }

    let retained = open_slave_device(&slave_path)?;
    Ok(Pty {
        master,
        _slave: retained,
        slave_path,
    })
}

/// Open a pty slave device by path.
///
/// Free-standing so [`open_pty`] can retain a slave before a [`Pty`] exists.
///
/// # Errors
///
/// Returns the `errno` description when the device cannot be opened.
fn open_slave_device(path: &Path) -> Result<OwnedFd, String> {
    let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|error| format!("pty slave path is not a valid C string: {error}"))?;
    // SAFETY: `c_path` is NUL-terminated and outlives the call.
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
    if fd == -1 {
        return Err(format!(
            "could not open pty slave {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `fd` is a fresh, exclusively-owned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Attach `command`'s standard streams to `pty`.
///
/// The child's three standard streams become the pty slave, so `isatty` holds
/// and a CLI renders its real interface — which is verified by
/// `a_child_on_the_pty_reports_a_tty` rather than assumed.
///
/// # What this deliberately does not do
///
/// It does not make the pty the child's **controlling terminal**. Doing that
/// requires `setsid` plus `TIOCSCTTY` between fork and exec, via
/// `CommandExt::pre_exec`. That was implemented, and it **hung the spawn** —
/// reproducibly, and still under `--test-threads=1`, so it is not merely the
/// documented fork-safety hazard of `pre_exec` in a multithreaded process. It
/// is not shipped on the strength of a plausible explanation.
///
/// The cost is specific and worth stating rather than burying: without a
/// controlling terminal the child receives no `SIGINT` from `^C` and no
/// `SIGWINCH` when [`Pty::resize`] runs. Output, input, and rendering all
/// work; interrupting a runaway CLI from the console does not, and a resize
/// updates the kernel's idea of the window without telling the child to
/// repaint.
///
/// The fix belongs after exec rather than between fork and exec — a launcher
/// that calls `setsid` in its own process and then execs the CLI, which is
/// safe because no fork is outstanding. That is a follow-up, not a hazard left
/// unmarked.
///
/// # Errors
///
/// Returns the failing step and its `errno`.
pub fn attach_to_pty(command: &mut tokio::process::Command, pty: &Pty) -> Result<(), String> {
    let stdin = pty.open_slave()?;
    let stdout = pty.open_slave()?;
    let stderr = pty.open_slave()?;
    command
        .stdin(std::process::Stdio::from(stdin))
        .stdout(std::process::Stdio::from(stdout))
        .stderr(std::process::Stdio::from(stderr));
    Ok(())
}

/// Where an attended session may run and what it may reach.
///
/// Every path is required. Nothing is defaulted or guessed, because each one
/// also appears in the Seatbelt profile — a wrong guess either fails opaquely
/// or silently widens containment.
pub struct AttendedSpec<'a> {
    /// The vendor CLI to launch.
    pub executable: &'a Path,
    pub args: &'a [String],
    /// The governed workspace. Readable, never writable from this tier.
    pub workspace_root: &'a Path,
    /// The writable copy-on-write clone whose diff is the reviewable artifact.
    pub clone_root: &'a Path,
    /// Disposable HOME and scratch, outside the clone.
    pub scratch_root: &'a Path,
    pub exec_paths: &'a [PathBuf],
    pub read_paths: &'a [PathBuf],
    /// Replay history retained for viewers attaching mid-session.
    pub scrollback_bytes: usize,
    /// How far a viewer may lag before it is given a gap instead of stalling
    /// the session.
    pub viewer_fanout: usize,
}

/// A running attended session.
///
/// Holding this holds the pty, which is what keeps the device name the sandbox
/// profile granted from being reissued to anyone else. Dropping it ends the
/// session's lease on that device.
///
/// # The apply boundary
///
/// This type deliberately exposes no way to merge its own work. The session's
/// output is a modified clone; turning that into a workspace change requires
/// `VcsBroker::diff_published_workspace_clone` to produce the reviewable diff
/// and `apply_clone_onto_parent` to land it, both driven by the surface that
/// owns the broker and the operator's authorization.
///
/// That separation is the tier's only remaining guarantee and it is structural
/// rather than procedural: an attended session runs a CLI whose native
/// mutators are live, so nothing inside the session can be trusted to decide
/// that its own diff is acceptable. Giving this type an `apply` method would
/// hand that decision to the least trustworthy component in the design.
pub struct AttendedSession {
    /// Live output, attachable by any number of viewers.
    pub session: std::sync::Arc<hsm_session_mux::Session>,
    pub child: tokio::process::Child,
    /// Whether the tier this session ran under governed individual tool calls.
    ///
    /// Always false for an attended session, and carried rather than assumed
    /// so the surface that later presents this session's diff states the
    /// guarantee the diff actually had. A reviewer looking at changes from the
    /// governed lanes is reading output that re-entered ToolRegistry for every
    /// write; a reviewer looking at these changes is not, and the two must not
    /// be presented as though they carry the same assurance.
    pub governs_tool_calls: bool,
    pty: Pty,
}

impl AttendedSession {
    /// Deliver operator keystrokes.
    ///
    /// # Errors
    ///
    /// Returns the write failure.
    pub fn write_input(&self, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut master = std::fs::File::from(
            self.pty
                .master
                .try_clone()
                .map_err(|error| format!("could not clone the pty master: {error}"))?,
        );
        master
            .write_all(bytes)
            .map_err(|error| format!("could not write to the session: {error}"))
    }

    /// Tell the session its viewer's window changed.
    ///
    /// # Errors
    ///
    /// Returns the `errno` description.
    pub fn resize(&self, rows: u16, cols: u16) -> Result<(), String> {
        self.pty.resize(rows, cols)
    }
}

/// Provision the writable copy-on-write clone an attended session runs in.
///
/// Delegates to the same governed broker path the vendor lane uses, so the
/// clone is digest-verified against its parent, lands under a governed slug,
/// and is reused rather than duplicated if the same session is retried.
///
/// The attended tier's only containment claim is that a session cannot escape
/// this clone, which makes provisioning it correctly load-bearing rather than
/// incidental — a hand-rolled copy would put the boundary itself outside the
/// broker's discipline.
///
/// # Errors
///
/// Propagates the broker's refusal. A vault root that is not broker-private
/// fails closed here rather than degrading to an ungoverned copy.
#[cfg(unix)]
pub fn provision_attended_clone(
    workspace_root: &Path,
    session_id: uuid::Uuid,
) -> Result<PathBuf, String> {
    super::coding_worker_runtime::clone_workspace_for_vendor_run(workspace_root, session_id)
}

/// The reviewable artifact an attended session produces.
///
/// Read-only against both trees and safe to call while the session is still
/// live, so an operator can see what a session has changed so far without
/// ending it.
///
/// This deliberately returns the diff rather than applying it. Applying is
/// `VcsBrokerVault::apply_clone_onto_parent`, reached only through an
/// authorized path — see the note on [`AttendedSession`] for why the component
/// running live native mutators must not be the one that decides its own diff
/// is acceptable.
///
/// # Errors
///
/// Propagates the broker's refusal, including a slug that is not governed.
#[cfg(unix)]
pub fn reviewable_diff(
    workspace_root: &Path,
    clone_root: &Path,
) -> Result<super::vcs_broker::WorkspaceCloneDiff, String> {
    use std::os::unix::fs::MetadataExt as _;

    let slug_of = |path: &Path| -> Result<String, String> {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .ok_or_else(|| format!("{} has no slug component", path.display()))
    };
    let parent_slug = slug_of(workspace_root)?;
    let clone_slug = slug_of(clone_root)?;
    let vault_root = workspace_root
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "workspace root has no vault root".to_string())?;
    let owner = std::fs::metadata(vault_root)
        .map_err(|error| format!("vault root is unreadable: {error}"))?;
    let vault = super::vcs_broker::VcsBrokerVault::open(vault_root, owner.uid(), owner.gid())?;
    vault.diff_published_workspace_clone(&parent_slug, &clone_slug)
}

/// Launch a vendor CLI on a pseudoterminal inside the attended containment
/// tier, streaming its output into an attachable session.
///
/// # Errors
///
/// Propagates pty allocation, profile construction, and spawn failures.
pub fn spawn_attended(spec: &AttendedSpec<'_>) -> Result<AttendedSession, String> {
    // Allocation precedes profile construction because the profile grants this
    // session's tty by name, and that name does not exist until now.
    let pty = open_pty()?;

    let containment = super::coding_worker_runtime::Containment::AttendedPty {
        clone_root: spec.clone_root,
        scratch_root: spec.scratch_root,
        exec_paths: spec.exec_paths,
        read_paths: spec.read_paths,
        tty_slave: pty.slave_path(),
    };
    let governs_tool_calls = containment.governs_tool_calls();
    let mut command = super::coding_worker_runtime::sandboxed_worker_command(
        spec.executable,
        spec.args,
        spec.workspace_root,
        containment,
    )?;
    attach_to_pty(&mut command, &pty)?;
    command.kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);

    let child = command
        .spawn()
        .map_err(|error| format!("attended session failed to start: {error}"))?;

    let session = std::sync::Arc::new(hsm_session_mux::Session::new(
        spec.scrollback_bytes,
        spec.viewer_fanout,
    ));

    // A blocking reader rather than `AsyncFd`, on purpose. Registering the
    // master with the reactor means putting it in non-blocking mode, and this
    // descriptor is also written to by `write_input` from arbitrary callers —
    // mixing the two modes on one shared descriptor is how partial-write bugs
    // appear under load. An attended session is human-paced and there is one
    // per operator, so a thread each is the cheaper trade.
    let pump_master = pty
        .master
        .try_clone()
        .map_err(|error| format!("could not clone the pty master for reading: {error}"))?;
    let pump_session = session.clone();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut file = std::fs::File::from(pump_master);
        let mut buffer = [0_u8; 8192];
        loop {
            match file.read(&mut buffer) {
                // A retained slave keeps the master open, so this is reached
                // only when the pty itself goes away.
                Ok(0) => break,
                // `Vec<u8>` converts into the mux's `Bytes` without this crate
                // taking a direct `bytes` dependency for one call site.
                Ok(n) => {
                    pump_session.publish(buffer[..n].to_vec());
                }
                Err(ref error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    Ok(AttendedSession {
        session,
        child,
        governs_tool_calls,
        pty,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_allocated_pty_names_a_real_device() {
        let pty = open_pty().expect("pty allocates");
        assert!(
            pty.slave_path().starts_with("/dev/"),
            "slave resolved to {}",
            pty.slave_path().display()
        );
        assert!(
            pty.slave_path().exists(),
            "{} should exist",
            pty.slave_path().display()
        );
    }

    /// Two *live* sessions must never be handed the same terminal — the
    /// failure `ptsname`'s static buffer produces under concurrency.
    ///
    /// The ptys are deliberately kept alive for the whole assertion. Dropping
    /// each one after reading its path would pass a device number back to the
    /// kernel for immediate reuse, and this test would then fail against
    /// perfectly correct code. That is not a testing artifact to work around:
    /// it is the reason [`Pty`] must be held across profile construction and
    /// spawn, since the profile grants this exact device by name.
    ///
    /// # Known flake — do not silence this without an explanation
    ///
    /// This was observed to fail once, reporting a duplicate device across two
    /// simultaneously-live ptys, while the whole suite ran in parallel. It has
    /// not reproduced since (three full-suite runs and three isolated runs).
    /// The cause is **not established**, and the obvious theory does not hold:
    /// `ptsname` is serialized here, and the kernel should not hand the same
    /// device to two open masters.
    ///
    /// It is left strict on purpose. If two live sessions ever do share a
    /// device, the sandbox profile grants each of them write access to the
    /// other's terminal, so a loud intermittent failure is worth far more than
    /// a quiet reliable one. Anyone who reproduces this should treat it as a
    /// real defect until proven otherwise, not relax the assertion.
    #[test]
    fn concurrently_allocated_live_ptys_are_distinct() {
        let handles: Vec<_> = (0..8).map(|_| std::thread::spawn(open_pty)).collect();
        let live: Vec<Pty> = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread joins").expect("pty allocates"))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        for pty in &live {
            assert!(
                seen.insert(pty.slave_path().to_path_buf()),
                "{} was handed to two live sessions",
                pty.slave_path().display()
            );
        }
    }

    /// The converse, pinned so the lease semantics stay documented by a test:
    /// once a `Pty` is dropped its device is free for reuse, which is exactly
    /// why the name must not be captured and used later.
    #[test]
    fn a_device_name_is_only_reserved_while_its_pty_lives() {
        let first = {
            let pty = open_pty().expect("pty allocates");
            pty.slave_path().to_path_buf()
        };
        // Not asserting reuse happens — that is the kernel's choice — only that
        // nothing here keeps the name reserved after the drop.
        assert!(first.starts_with("/dev/"));
    }

    /// The slave must be openable, since the sandbox profile grants it and the
    /// child depends on it existing.
    #[test]
    fn the_slave_device_can_be_opened() {
        let pty = open_pty().expect("pty allocates");
        let fd = pty.open_slave().expect("slave opens");
        assert!(fd.as_raw_fd() >= 0);
    }

    #[test]
    fn a_pty_accepts_a_window_size() {
        let pty = open_pty().expect("pty allocates");
        pty.resize(24, 80).expect("resize succeeds");
        pty.resize(60, 200).expect("resize succeeds");
    }

    /// The master must be readable as a normal descriptor, because that is how
    /// session output reaches the mux.
    #[test]
    fn the_master_descriptor_is_valid() {
        let pty = open_pty().expect("pty allocates");
        assert!(pty.master_fd() >= 0);
    }

    /// The whole chain, end to end: a real child on the pty, its output read
    /// back off the master. This is what proves `pre_exec` runs without
    /// aborting the spawn and that the slave really is the child's stdout.
    #[tokio::test]
    async fn a_child_on_the_pty_writes_output_the_master_can_read() {
        use std::io::Read;

        let pty = open_pty().expect("pty allocates");
        let mut command = tokio::process::Command::new("/bin/sh");
        command.arg("-c").arg("printf 'attended-ok'");
        attach_to_pty(&mut command, &pty).expect("pty attaches");

        let mut child = command.spawn().expect("child spawns");
        let status = child.wait().await.expect("child exits");
        assert!(status.success(), "child exited with {status:?}");

        // The retained slave keeps the master readable after the child exits,
        // so the tail of the session survives to be read here. Without it this
        // read would fail with EIO.
        let mut master = std::fs::File::from(
            pty.master
                .try_clone()
                .expect("master clones for the read side"),
        );
        let mut buffer = [0_u8; 256];
        let read = master.read(&mut buffer).expect("master yields output");
        let seen = String::from_utf8_lossy(&buffer[..read]);
        assert!(
            seen.contains("attended-ok"),
            "expected the child's output on the master, saw {seen:?}"
        );
    }

    /// A child on a pty must see a terminal — that is the entire reason this
    /// tier exists rather than reusing the piped lanes.
    #[tokio::test]
    async fn a_child_on_the_pty_reports_a_tty() {
        let pty = open_pty().expect("pty allocates");
        let mut command = tokio::process::Command::new("/bin/sh");
        // `test -t 1` is true only when stdout is a terminal.
        command.arg("-c").arg("test -t 1");
        attach_to_pty(&mut command, &pty).expect("pty attaches");

        let status = command
            .spawn()
            .expect("child spawns")
            .wait()
            .await
            .expect("child exits");
        assert!(
            status.success(),
            "the child did not see a tty on stdout ({status:?})"
        );
    }
}
