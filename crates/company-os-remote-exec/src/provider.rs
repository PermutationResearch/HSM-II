//! The provider seam: who creates and destroys sandboxes, and what they cost.
//!
//! A provider owns only lifecycle (provision, endpoint, destroy). Everything a
//! run does inside the sandbox goes through the exec server protocol, so the
//! same server binary and client work against any provider. The E2B-protocol
//! provider lives in [`crate::e2b`]; [`LocalProcessProvider`] is here.

use crate::client::SandboxEndpoint;
use crate::protocol::MemoryProjection;
use anyhow::{bail, Result};
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SandboxShape {
    pub vcpus: u32,
    pub memory_mib: u32,
}

/// Per-second usage pricing. Plan fees, egress, and storage are excluded;
/// the design note covers them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RateCard {
    pub name: &'static str,
    pub nano_usd_per_vcpu_second: u64,
    pub nano_usd_per_gib_second: u64,
}

impl RateCard {
    /// E2B Hobby/Pro usage rates as published on https://e2b.dev/pricing,
    /// read 2026-09-30: $0.000014 per vCPU-second, $0.0000045 per GiB-second.
    pub const E2B_2026_09: RateCard = RateCard {
        name: "e2b-usage-2026-09-30",
        nano_usd_per_vcpu_second: 14_000,
        nano_usd_per_gib_second: 4_500,
    };

    /// Estimated usage cost in nano-USD, rounded up.
    pub fn estimate_nano_usd(&self, shape: SandboxShape, duration: Duration) -> u64 {
        // Scale by 1024 so MiB pricing stays exact in integers.
        let per_second_x1024 =
            u128::from(shape.vcpus) * u128::from(self.nano_usd_per_vcpu_second) * 1024
                + u128::from(shape.memory_mib) * u128::from(self.nano_usd_per_gib_second);
        let total = per_second_x1024 * duration.as_millis();
        let divisor = 1024 * 1000;
        u64::try_from(total.div_ceil(divisor)).unwrap_or(u64::MAX)
    }

    /// Estimated usage cost in micro-USD, rounded up.
    pub fn estimate_micro_usd(&self, shape: SandboxShape, duration: Duration) -> u64 {
        self.estimate_nano_usd(shape, duration).div_ceil(1000)
    }
}

/// Everything a provider needs to boot one run's sandbox. The verifying key
/// is public; no signing key or provider credential enters the sandbox.
#[derive(Clone, Debug)]
pub struct SandboxSpec {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub shape: SandboxShape,
    pub memory: MemoryProjection,
    pub verifying_key: [u8; 32],
    /// Sandbox-side backstop: the exec server exits after this even if the
    /// host never tears it down. Mirrors E2B's sandbox timeout.
    pub max_lifetime: Duration,
    /// Outbound destinations the sandbox may reach: domains, `*.` wildcard
    /// domains, IPs, or CIDRs. Empty means no internet. The host provisions
    /// before it issues the run grant, so it passes the egress ceiling it
    /// will sign here; this must never exceed the grant's `egress_domains`.
    /// Loopback entries name the sandbox itself and are ignored.
    /// [`LocalProcessProvider`] has no network policy and ignores this, and a
    /// [`crate::VibemonProvider`] guest has no network card, so it reaches none.
    pub egress_allow: Vec<String>,
}

impl SandboxSpec {
    pub fn validate(&self) -> Result<()> {
        if self.memory.company_id != self.company_id || self.memory.run_id != self.run_id {
            bail!("memory projection belongs to another run or company");
        }
        if self.shape.vcpus == 0 || self.shape.memory_mib == 0 {
            bail!("sandbox shape must have at least one vCPU and some memory");
        }
        if self.max_lifetime.is_zero() {
            bail!("sandbox max lifetime must be positive");
        }
        Ok(())
    }
}

pub trait Sandbox: Send + Sync {
    fn id(&self) -> &str;
    /// Where the exec server answers, with any provider edge headers.
    fn endpoint(&self) -> SandboxEndpoint;
    /// The workspace path as the exec server sees it. Run grants must list
    /// it (or a parent) in `workspace_roots`.
    fn workspace_root(&self) -> &Path;
    fn shape(&self) -> SandboxShape;
    fn rate_card(&self) -> &RateCard;
    fn started_at(&self) -> Instant;
    /// Destroy the sandbox and return its billed lifetime. Dropping a
    /// sandbox without calling this must also destroy it.
    fn destroy(self: Box<Self>) -> Result<Duration>;
}

pub trait SandboxProvider {
    fn provision(&self, spec: &SandboxSpec) -> Result<Box<dyn Sandbox>>;
}

#[cfg(unix)]
pub use local::LocalProcessProvider;

#[cfg(unix)]
mod local {
    use super::{RateCard, Sandbox, SandboxEndpoint, SandboxProvider, SandboxShape, SandboxSpec};
    use crate::protocol::{LISTENING_BANNER, PROJECTION_FILE};
    use anyhow::{anyhow, Context, Result};
    use company_os_run_capability::encode_base64_key_material;
    use std::fs::{self, OpenOptions};
    use std::io::{BufRead, BufReader, Write};
    use std::net::SocketAddr;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use uuid::Uuid;

    const BOOT_TIMEOUT: Duration = Duration::from_secs(10);

    /// Runs the exec server as a host process in a private temp directory.
    ///
    /// This is a protocol stand-in for development and tests. It is **not**
    /// isolation: commands run as the host user, the read-only memory mount
    /// is enforced by file modes only, and there is no network policy.
    pub struct LocalProcessProvider {
        server_binary: PathBuf,
        rate_card: RateCard,
    }

    impl LocalProcessProvider {
        /// `rate_card` prices the run as if it ran on the remote provider the
        /// local sandbox stands in for.
        pub fn new(server_binary: impl Into<PathBuf>, rate_card: RateCard) -> Self {
            Self {
                server_binary: server_binary.into(),
                rate_card,
            }
        }
    }

    impl SandboxProvider for LocalProcessProvider {
        fn provision(&self, spec: &SandboxSpec) -> Result<Box<dyn Sandbox>> {
            spec.validate()?;
            let tempdir = tempfile::Builder::new()
                .prefix("companyos-sandbox-")
                .tempdir()
                .context("create sandbox root")?;
            let root = tempdir.path().canonicalize()?;
            for directory in ["workspace", "memory", "proposals", "artifacts", "tmp"] {
                fs::create_dir(root.join(directory))?;
                fs::set_permissions(root.join(directory), fs::Permissions::from_mode(0o700))?;
            }
            let mut projection = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o444)
                .open(root.join("memory").join(PROJECTION_FILE))?;
            projection.write_all(&spec.memory.to_bytes()?)?;
            projection.sync_all()?;
            fs::set_permissions(root.join("memory"), fs::Permissions::from_mode(0o555))?;

            let child = Command::new(&self.server_binary)
                .arg("--root")
                .arg(&root)
                .args(["--run-id", &spec.run_id.to_string()])
                .args(["--company-id", &spec.company_id.to_string()])
                .args([
                    "--verifying-key",
                    &encode_base64_key_material(&spec.verifying_key),
                ])
                .args([
                    "--max-lifetime-secs",
                    &spec.max_lifetime.as_secs().max(1).to_string(),
                ])
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .process_group(0)
                .spawn()
                .with_context(|| format!("start {}", self.server_binary.display()))?;
            // The sandbox owns the child before any fallible boot step, so a
            // failed boot tears the process and directory down in Drop.
            let mut sandbox = LocalSandbox {
                id: format!("local-{}", Uuid::new_v4()),
                child: Some(child),
                root: root.clone(),
                workspace: root.join("workspace"),
                tempdir: Some(tempdir),
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                shape: spec.shape,
                rate_card: self.rate_card.clone(),
                started_at: Instant::now(),
            };
            sandbox.address = sandbox.await_listening()?;
            Ok(Box::new(sandbox))
        }
    }

    struct LocalSandbox {
        id: String,
        child: Option<Child>,
        root: PathBuf,
        workspace: PathBuf,
        tempdir: Option<TempDir>,
        address: SocketAddr,
        shape: SandboxShape,
        rate_card: RateCard,
        started_at: Instant,
    }

    impl LocalSandbox {
        fn await_listening(&mut self) -> Result<SocketAddr> {
            let stdout = self
                .child
                .as_mut()
                .and_then(|child| child.stdout.take())
                .ok_or_else(|| anyhow!("exec server stdout is unavailable"))?;
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let mut line = String::new();
                let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
                let _ = sender.send(result);
            });
            let line = receiver
                .recv_timeout(BOOT_TIMEOUT)
                .map_err(|_| anyhow!("exec server did not report a listening address"))??;
            line.trim()
                .strip_prefix(LISTENING_BANNER)
                .ok_or_else(|| anyhow!("unexpected exec server banner: {}", line.trim()))?
                .parse()
                .context("parse exec server address")
        }

        fn teardown(&mut self) -> Result<()> {
            if let Some(mut child) = self.child.take() {
                if child.try_wait()?.is_none() {
                    // SAFETY: the server was started in its own process group.
                    unsafe {
                        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                    }
                }
                child.wait()?;
            }
            if let Some(tempdir) = self.tempdir.take() {
                // The read-only memory directory must be writable again for
                // its files to be removed.
                let memory = self.root.join("memory");
                if memory.exists() {
                    fs::set_permissions(&memory, fs::Permissions::from_mode(0o700))?;
                }
                tempdir.close().context("remove sandbox root")?;
            }
            Ok(())
        }
    }

    impl Sandbox for LocalSandbox {
        fn id(&self) -> &str {
            &self.id
        }
        fn endpoint(&self) -> SandboxEndpoint {
            SandboxEndpoint::Socket(self.address)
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
            self.teardown()?;
            Ok(self.started_at.elapsed())
        }
    }

    impl Drop for LocalSandbox {
        fn drop(&mut self) {
            let _ = self.teardown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RateCard, SandboxShape};
    use std::time::Duration;

    #[test]
    fn e2b_rate_card_prices_a_ten_minute_two_by_two_run_at_2_22_cents() {
        let shape = SandboxShape {
            vcpus: 2,
            memory_mib: 2048,
        };
        // 600 s x (2 x $0.000014 + 2 x $0.0000045) = $0.0222
        assert_eq!(
            RateCard::E2B_2026_09.estimate_micro_usd(shape, Duration::from_secs(600)),
            22_200
        );
    }

    #[test]
    fn partial_units_round_up_so_short_runs_are_never_free() {
        let shape = SandboxShape {
            vcpus: 1,
            memory_mib: 1,
        };
        assert_eq!(
            RateCard::E2B_2026_09.estimate_micro_usd(shape, Duration::from_millis(1)),
            1
        );
    }
}
