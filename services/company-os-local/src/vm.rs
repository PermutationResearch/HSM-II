//! Boot the Rust init with a private initramfs, no host mounts, disk or NIC.
//! The caller supplies only the records. The operator supplies the kernel.
use anyhow::{ensure, Context, Result};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

pub fn tally(input: &str) -> Result<String> {
    let kernel =
        PathBuf::from(env::var_os("COMPANY_VM_KERNEL").context("Set up the Linux kernel first")?);
    let guest = env::current_exe()?
        .parent()
        .context("Missing engine directory")?
        .join("tally-init");
    ensure!(
        guest.is_file() && kernel.is_file(),
        "Install the Linux worker and kernel before using the VM"
    );
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::copy(guest, root.join("init"))?;
    fs::write(root.join("records"), input)?;
    let archive = root.join("boot.cpio");
    let mut cpio = Command::new("/usr/bin/cpio")
        .args(["-o", "-H", "newc"])
        .env_clear()
        .current_dir(root)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(fs::File::create(&archive)?)
        .spawn()?;
    let sent = cpio
        .stdin
        .take()
        .context("Missing archive pipe")?
        .write_all(b"init\nrecords\n");
    ensure!(
        cpio.wait()?.success() && sent.is_ok(),
        "Could not prepare VM input"
    );
    let mut vm = Command::new("/opt/homebrew/bin/qemu-system-aarch64");
    vm.env_clear()
        .current_dir(root)
        .args([
            "-machine",
            "virt",
            "-accel",
            "hvf",
            "-cpu",
            "host",
            "-m",
            "256M",
            "-nodefaults",
            "-no-user-config",
            "-nographic",
            "-no-reboot",
            "-monitor",
            "none",
            "-nic",
            "none",
            "-serial",
            "stdio",
            "-kernel",
        ])
        .arg(kernel)
        .arg("-initrd")
        .arg(archive)
        .args(["-append", "console=ttyAMA0 panic=1 quiet"]);
    let output = crate::sandbox::bounded(&mut vm, "", 15)
        .context("Could not run the isolated Linux worker")?;
    let records: Vec<_> = input.lines().map(str::trim).collect();
    let rows = output
        .split_once("BEGIN-TALLY")
        .and_then(|(_, tail)| tail.split_once("END-TALLY"))
        .context("The Linux worker did not finish")?
        .0
        .trim();
    let mut total = 0;
    let mut report = Vec::new();
    for row in rows.lines() {
        let (pos, count) = row.split_once(' ').context("Unexpected worker response")?;
        let line = records
            .get(pos.parse::<usize>()?)
            .context("Invalid record reference")?;
        let n = count.parse::<usize>()?;
        ensure!(n > 0 && n <= records.len(), "Invalid count");
        total += n;
        report.push(format!("{n} × {line}"));
    }
    ensure!(
        total == records.iter().filter(|r| !r.is_empty()).count(),
        "Incomplete worker result"
    );
    Ok(report.join("\n"))
}
