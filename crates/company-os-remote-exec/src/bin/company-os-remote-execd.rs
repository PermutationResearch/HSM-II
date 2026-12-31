//! In-sandbox exec server. Started by a sandbox provider after it has written
//! the directory layout and memory projection under `--root`.
//!
//! ```text
//! company-os-remote-execd --root <dir> --run-id <uuid> --company-id <uuid> \
//!     --verifying-key base64:<32 bytes> --max-lifetime-secs <n> [--listen 127.0.0.1:0]
//! ```
//!
//! Inside a microVM it is the init process: `--guest true` serves the virtio
//! console port instead of TCP, and `--command-uid <n>` keeps commands from
//! running as root. `--workspace-tag <tag>` mounts the host's shared checkout as
//! the workspace.
//!
//! Prints `company-os-remote-execd listening <addr>` on stdout once bound.
//! Exits on `POST /v1/shutdown` or when the lifetime elapses, whichever is
//! first; the lifetime is the sandbox-side backstop for a host that dies
//! without tearing the sandbox down.

#[cfg(unix)]
fn main() {
    if let Err(error) = run() {
        eprintln!("company-os-remote-execd: {error:#}");
        std::process::exit(70);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("company-os-remote-execd: only unix sandboxes are supported");
    std::process::exit(70);
}

#[cfg(unix)]
fn run() -> anyhow::Result<()> {
    use anyhow::{anyhow, bail, Context};
    use company_os_remote_exec::protocol::LISTENING_BANNER;
    use company_os_remote_exec::server::{serve, Server, ServerConfig};
    use company_os_run_capability::decode_base64_key_material;
    use std::io::Write;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::time::Duration;

    let mut root = None;
    let mut run_id = None;
    let mut company_id = None;
    let mut verifying_key = None;
    let mut lifetime = None;
    let mut command_uid = None;
    let mut offline = false;
    let mut guest = false;
    let mut workspace_tag: Option<String> = None;
    let mut listen = "127.0.0.1:0".to_owned();
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| anyhow!("{flag} requires a value"))?;
        match flag.as_str() {
            "--root" => root = Some(PathBuf::from(value)),
            "--run-id" => run_id = Some(value.parse().context("--run-id")?),
            "--company-id" => company_id = Some(value.parse().context("--company-id")?),
            "--verifying-key" => {
                let bytes = decode_base64_key_material(&value, "--verifying-key")
                    .map_err(|error| anyhow!(error))?;
                let key: [u8; 32] = bytes
                    .try_into()
                    .map_err(|_| anyhow!("--verifying-key must be 32 bytes"))?;
                verifying_key = Some(key);
            }
            "--max-lifetime-secs" => {
                lifetime = Some(Duration::from_secs(
                    value.parse().context("--max-lifetime-secs")?,
                ))
            }
            "--listen" => listen = value,
            "--offline" => offline = value.parse().context("--offline")?,
            "--command-uid" => command_uid = Some(value.parse().context("--command-uid")?),
            "--workspace-tag" => workspace_tag = Some(value),
            "--guest" => guest = value.parse().context("--guest")?,
            other => bail!("unknown flag {other}"),
        }
    }
    let config = ServerConfig {
        root: root.ok_or_else(|| anyhow!("--root is required"))?,
        run_id: run_id.ok_or_else(|| anyhow!("--run-id is required"))?,
        company_id: company_id.ok_or_else(|| anyhow!("--company-id is required"))?,
        verifying_key: verifying_key.ok_or_else(|| anyhow!("--verifying-key is required"))?,
        command_uid,
        offline,
    };
    let lifetime = lifetime.ok_or_else(|| anyhow!("--max-lifetime-secs is required"))?;
    if lifetime.is_zero() {
        bail!("--max-lifetime-secs must be positive");
    }

    std::thread::spawn(move || {
        std::thread::sleep(lifetime);
        eprintln!("company-os-remote-execd: lifetime elapsed; exiting");
        std::process::exit(0);
    });
    if guest {
        return serve_guest(config, workspace_tag.as_deref());
    }
    let server = Server::load(config)?;
    let listener = TcpListener::bind(&listen).with_context(|| format!("bind {listen}"))?;
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{LISTENING_BANNER}{}", listener.local_addr()?)?;
    stdout.flush()?;
    drop(stdout);
    serve(listener, server)
}

#[cfg(target_os = "linux")]
fn serve_guest(
    config: company_os_remote_exec::server::ServerConfig,
    workspace_tag: Option<&str>,
) -> anyhow::Result<()> {
    use company_os_remote_exec::{guest, server::Server};

    guest::mount_kernel_filesystems()?;
    if let Some(tag) = workspace_tag {
        guest::mount_shared(tag, &config.root.join("workspace"))?;
    }
    guest::serve(&Server::load(config)?)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn serve_guest(
    _config: company_os_remote_exec::server::ServerConfig,
    _workspace_tag: Option<&str>,
) -> anyhow::Result<()> {
    anyhow::bail!("--guest runs only as the init process of a Linux microVM")
}
