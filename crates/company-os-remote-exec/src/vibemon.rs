//! One microVM per run, on this machine, through vibemon's `vmon vmm`
//! (Hypervisor.framework on macOS, KVM on Linux).
//!
//! The provider builds the guest's entire filesystem in memory: the Linux
//! exec server as init, plus the memory projection. It attaches no disk and no
//! network card, so a guest reaches the host only by answering requests on its
//! console port and, when the caller asks for it, through one ovnfs checkout
//! mounted as the workspace. A loopback listener forwards the ordinary client
//! protocol to that port.

use crate::client::SandboxEndpoint;
use crate::http;
use crate::initramfs::Initramfs;
use crate::protocol::PROJECTION_FILE;
use crate::provider::{RateCard, Sandbox, SandboxProvider, SandboxShape, SandboxSpec};
use crate::serial;
use crate::server::MAX_ARTIFACT_BYTES;
use anyhow::{anyhow, bail, Context, Result};
use company_os_run_capability::encode_base64_key_material;
use std::fs::{self, File, Permissions};
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;
use uuid::Uuid;

const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// `vmon vmm --timeout-secs` accepts at most a day.
const MAX_LIFETIME_SECS: u64 = 86_400;
const GUEST_ROOT: &str = "/sandbox";
/// Who commands run as when no checkout decides it.
const COMMAND_UID: u32 = 1000;
const WORKSPACE_TAG: &str = "workspace";

/// An ovnfs checkout to mount as the guest's workspace. ovnfs keeps a guest's
/// writes in the checkout; the folder it was opened on does not change.
#[derive(Clone, Debug)]
pub struct SharedCheckout {
    /// The socket `ovnfs share CHECKOUT [--rw]` prints.
    pub socket: PathBuf,
    /// Needs a share made with `--rw`.
    pub writable: bool,
}

pub struct VibemonProvider {
    /// vibemon binary, signed with the hypervisor entitlement on macOS.
    pub vmon: PathBuf,
    /// Guest kernel from the same vibemon release.
    pub kernel: PathBuf,
    /// `company-os-remote-execd` built for the guest: static Linux, same CPU.
    pub guest_server: PathBuf,
    /// `None` gives each run an empty workspace in guest memory.
    pub checkout: Option<SharedCheckout>,
    pub rate_card: RateCard,
}

impl VibemonProvider {
    /// Shared files keep their host owner, so commands must run as that user
    /// to use them.
    fn command_uid(&self) -> Result<u32> {
        let Some(checkout) = &self.checkout else {
            return Ok(COMMAND_UID);
        };
        let owner = fs::metadata(&checkout.socket)
            .with_context(|| format!("find shared checkout {}", checkout.socket.display()))?
            .uid();
        if owner == 0 {
            bail!("a checkout shared by root would make guest commands root");
        }
        Ok(owner)
    }

    fn initramfs(&self, spec: &SandboxSpec, command_uid: u32) -> Result<Vec<u8>> {
        let server = fs::read(&self.guest_server)
            .with_context(|| format!("read {}", self.guest_server.display()))?;
        let mut archive = Initramfs::default();
        for directory in ["dev", "proc", "sys", "sandbox"] {
            archive.directory(directory, 0o755, 0);
        }
        // Init needs both before it can mount /dev.
        archive.character_device("dev/console", 0o600, (5, 1));
        archive.character_device("dev/null", 0o666, (1, 3));
        archive.file("init", 0o755, &server);
        for directory in ["workspace", "proposals", "tmp"] {
            archive.directory(&format!("sandbox/{directory}"), 0o700, command_uid);
        }
        archive.directory("sandbox/artifacts", 0o755, 0);
        archive.directory("sandbox/memory", 0o555, 0);
        archive.file(
            &format!("sandbox/memory/{PROJECTION_FILE}"),
            0o444,
            &spec.memory.to_bytes()?,
        );
        Ok(archive.finish())
    }

    fn spawn(&self, spec: &SandboxSpec, directory: &Path) -> Result<Child> {
        let command_uid = self.command_uid()?;
        let initrd = directory.join("initrd");
        fs::write(&initrd, self.initramfs(spec, command_uid)?)?;
        let console = File::create(directory.join("console.log"))?;
        let lifetime = spec.max_lifetime.as_secs().max(1);
        // The kernel hands everything after `--` to init as arguments.
        let mut cmdline = format!(
            "console=ttyS0 quiet reboot=t panic=-1 rdinit=/init -- --guest true --root {GUEST_ROOT} \
             --command-uid {command_uid} --run-id {} --company-id {} --verifying-key {} \
             --max-lifetime-secs {lifetime}",
            spec.run_id,
            spec.company_id,
            encode_base64_key_material(&spec.verifying_key),
        );
        let mut command = Command::new(&self.vmon);
        command.arg("vmm");
        if let Some(checkout) = &self.checkout {
            cmdline.push_str(&format!(" --workspace-tag {WORKSPACE_TAG}"));
            let access = if checkout.writable { "rw" } else { "ro" };
            command.arg("--remote-fs").arg(format!(
                "{WORKSPACE_TAG}:{}:{access}",
                checkout.socket.display()
            ));
        }
        command
            .arg("--kernel")
            .arg(&self.kernel)
            .arg("--initrd")
            .arg(&initrd)
            .args(["--cmdline", &cmdline])
            .args(["--cpus", &spec.shape.vcpus.to_string()])
            .args(["--mem", &spec.shape.memory_mib.to_string()])
            .args(["--timeout-secs", &lifetime.to_string()])
            .args(["--rng", "--console-agent", "--agent-sock"])
            .arg(directory.join("guest.sock"))
            .env_clear()
            .stdin(Stdio::null())
            .stdout(console.try_clone()?)
            .stderr(console)
            .process_group(0)
            .spawn()
            .with_context(|| format!("start {}", self.vmon.display()))
    }
}

impl SandboxProvider for VibemonProvider {
    fn provision(&self, spec: &SandboxSpec) -> Result<Box<dyn Sandbox>> {
        spec.validate()?;
        if spec.max_lifetime.as_secs() > MAX_LIFETIME_SECS {
            bail!("a microVM sandbox lives at most {MAX_LIFETIME_SECS} seconds");
        }
        let started_at = Instant::now();
        // vibemon refuses a socket directory that other users can enter.
        let directory = tempfile::Builder::new()
            .prefix("companyos-vm-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .context("create microVM directory")?;
        // The guard owns the VM before any fallible boot step.
        let mut machine = Machine(self.spawn(spec, directory.path())?);
        let guest = machine
            .await_ready(&directory.path().join("guest.sock"))
            .with_context(|| console_tail(directory.path()))?;
        Ok(Box::new(VibemonSandbox {
            id: format!("vibemon-{}", Uuid::new_v4()),
            forwarder: Forwarder::start(guest)?,
            machine,
            _directory: directory,
            workspace: Path::new(GUEST_ROOT).join("workspace"),
            shape: spec.shape,
            rate_card: self.rate_card.clone(),
            started_at,
        }))
    }
}

fn console_tail(directory: &Path) -> String {
    let console = fs::read(directory.join("console.log")).unwrap_or_default();
    let tail = console.len().saturating_sub(2000);
    format!(
        "microVM did not become ready; end of its console:\n{}",
        String::from_utf8_lossy(&console[tail..])
    )
}

/// Kills the VM when dropped.
struct Machine(Child);

impl Machine {
    fn await_ready(&mut self, socket: &Path) -> Result<UnixStream> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        let guest = loop {
            if let Ok(guest) = UnixStream::connect(socket) {
                break guest;
            }
            if let Some(status) = self.0.try_wait()? {
                bail!("vmon exited with {status}");
            }
            if Instant::now() >= deadline {
                bail!("vmon did not open its guest socket");
            }
            thread::sleep(Duration::from_millis(5));
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        guest.set_read_timeout(Some(remaining.max(Duration::from_millis(1))))?;
        serial::write_request(&guest, unix_millis()?, &[])?;
        if !serial::read_frame(&guest, MAX_RESPONSE_BYTES)?.is_empty() {
            bail!("unexpected answer to the readiness probe");
        }
        guest.set_read_timeout(None)?;
        Ok(guest)
    }

    fn kill(&mut self) -> Result<()> {
        if self.0.try_wait()?.is_none() {
            // SAFETY: vmon was started in its own process group.
            unsafe {
                libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL);
            }
        }
        self.0.wait()?;
        Ok(())
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.kill();
    }
}

fn unix_millis() -> Result<u64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH)?;
    Ok(u64::try_from(elapsed.as_millis())?)
}

/// Loopback listener that carries client connections to the guest in turn.
struct Forwarder {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Forwarder {
    fn start(guest: UnixStream) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).context("bind sandbox listener")?;
        let address = listener.local_addr()?;
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let accept = thread::spawn(move || accept_clients(&listener, guest, &stop));
        Ok(Self {
            address,
            stopping,
            accept: Some(accept),
        })
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wake the blocking accept so it sees the flag.
        let _ = TcpStream::connect(self.address);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

fn accept_clients(listener: &TcpListener, guest: UnixStream, stop: &AtomicBool) {
    let guest = Arc::new(Mutex::new(guest));
    for client in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(client) = client else { continue };
        let guest = Arc::clone(&guest);
        thread::spawn(move || {
            if let Err(error) = forward(&client, &guest) {
                eprintln!("microVM sandbox request failed: {error:#}");
            }
        });
    }
}

/// The whole request is read before the guest is locked, so a slow client
/// holds up nobody. The wait for an answer has no timeout: the guest bounds
/// every command, and killing the VM closes the socket.
fn forward(client: &TcpStream, guest: &Mutex<UnixStream>) -> Result<()> {
    client.set_read_timeout(Some(IO_TIMEOUT))?;
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(client);
    let mut request = http::read_request_head(&mut reader)?;
    http::read_request_body(&mut reader, &mut request, MAX_ARTIFACT_BYTES)?;
    let headers: Vec<(&str, &str)> = request
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .filter(|(name, _)| !matches!(*name, "host" | "content-length" | "connection"))
        .collect();
    let mut bytes = Vec::new();
    http::write_request(
        &mut bytes,
        &request.method,
        "sandbox",
        &request.path,
        &headers,
        &request.body,
    )?;
    let response = {
        let guest = guest.lock().map_err(|_| anyhow!("guest port poisoned"))?;
        serial::write_request(&*guest, unix_millis()?, &bytes)?;
        serial::read_frame(&*guest, MAX_RESPONSE_BYTES)?
    };
    let mut client = client;
    client.write_all(&response)?;
    Ok(())
}

struct VibemonSandbox {
    id: String,
    // Declaration order is drop order: stop accepting, kill the VM, then
    // remove the directory it was using.
    forwarder: Forwarder,
    machine: Machine,
    _directory: TempDir,
    workspace: PathBuf,
    shape: SandboxShape,
    rate_card: RateCard,
    started_at: Instant,
}

impl Sandbox for VibemonSandbox {
    fn id(&self) -> &str {
        &self.id
    }
    fn endpoint(&self) -> SandboxEndpoint {
        SandboxEndpoint::Socket(self.forwarder.address)
    }
    fn workspace_root(&self) -> &Path {
        &self.workspace
    }
    fn shape(&self) -> SandboxShape {
        self.shape
    }
    fn rate_card(&self) -> &RateCard {
        &self.rate_card
    }
    fn started_at(&self) -> Instant {
        self.started_at
    }
    fn destroy(mut self: Box<Self>) -> Result<Duration> {
        self.machine.kill()?;
        Ok(self.started_at.elapsed())
    }
}
