use crate::{daemon_runtime::shutdown_daemon, probe_daemon, DaemonHealth, DevicePaths};
use std::{
    env,
    fs::OpenOptions,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonAction {
    Start,
    Stop,
    Restart,
    Status,
}

pub fn control_daemon(paths: &DevicePaths, action: DaemonAction) -> Result<DaemonHealth, String> {
    match action {
        DaemonAction::Status => Ok(probe_daemon(paths, Duration::from_millis(500))),
        DaemonAction::Start => start(paths),
        DaemonAction::Stop => stop(paths),
        DaemonAction::Restart => {
            stop(paths).ok();
            start(paths)
        }
    }
}

fn start(paths: &DevicePaths) -> Result<DaemonHealth, String> {
    let current = probe_daemon(paths, Duration::from_millis(250));
    if current.healthy {
        return Ok(current);
    }
    paths
        .ensure_private()
        .map_err(|error| format!("prepare local directories: {error}"))?;
    if env::var("COMPANYOS_SERVICE_MODE").as_deref() == Ok("direct") {
        start_direct(paths)?;
    } else {
        start_platform_service()?;
    }
    wait_for(paths, true, Duration::from_secs(5))
}

fn stop(paths: &DevicePaths) -> Result<DaemonHealth, String> {
    if env::var("COMPANYOS_SERVICE_MODE").as_deref() == Ok("direct") {
        if probe_daemon(paths, Duration::from_millis(250)).healthy {
            shutdown_daemon(paths, Duration::from_secs(2))?;
        }
    } else {
        stop_platform_service()?;
    }
    wait_for(paths, false, Duration::from_secs(5))
}

fn start_direct(paths: &DevicePaths) -> Result<(), String> {
    let binary = env::var_os("COMPANYOS_DAEMON_BIN")
        .ok_or("COMPANYOS_DAEMON_BIN is required in direct service mode")?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_path())
        .map_err(|error| format!("open daemon log: {error}"))?;
    let stderr = log
        .try_clone()
        .map_err(|error| format!("clone daemon log: {error}"))?;
    Command::new(binary)
        .arg("--foreground")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|error| format!("start companyos-daemon: {error}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn start_platform_service() -> Result<(), String> {
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    let domain = format!("gui/{uid}");
    let label = format!("{domain}/com.companyos.daemon");
    let agent = env::var_os("COMPANYOS_LAUNCH_AGENT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env::var_os("HOME").unwrap_or_default())
                .join("Library/LaunchAgents/com.companyos.daemon.plist")
        });
    if !agent.is_file() {
        return Err(format!(
            "launch agent is not installed: {}",
            agent.display()
        ));
    }
    let _ = Command::new("launchctl")
        .args(["bootstrap", &domain])
        .arg(&agent)
        .output();
    command_success(
        Command::new("launchctl").args(["kickstart", "-k", &label]),
        "start launch agent",
    )
}

#[cfg(target_os = "macos")]
fn stop_platform_service() -> Result<(), String> {
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    command_success(
        Command::new("launchctl").args(["bootout", &format!("gui/{uid}/com.companyos.daemon")]),
        "stop launch agent",
    )
}

#[cfg(target_os = "linux")]
fn start_platform_service() -> Result<(), String> {
    command_success(
        Command::new("systemctl").args(["--user", "start", "companyos-daemon.service"]),
        "start user service",
    )
}

#[cfg(target_os = "linux")]
fn stop_platform_service() -> Result<(), String> {
    command_success(
        Command::new("systemctl").args(["--user", "stop", "companyos-daemon.service"]),
        "stop user service",
    )
}

#[cfg(target_os = "windows")]
fn start_platform_service() -> Result<(), String> {
    command_success(
        Command::new("schtasks").args(["/Run", "/TN", "CompanyOS Daemon"]),
        "start scheduled task",
    )
}

#[cfg(target_os = "windows")]
fn stop_platform_service() -> Result<(), String> {
    command_success(
        Command::new("schtasks").args(["/End", "/TN", "CompanyOS Daemon"]),
        "stop scheduled task",
    )
}

fn command_success(command: &mut Command, description: &str) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|error| format!("{description}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{description}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn wait_for(paths: &DevicePaths, healthy: bool, timeout: Duration) -> Result<DaemonHealth, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let status = probe_daemon(paths, Duration::from_millis(200));
        if status.healthy == healthy {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "daemon did not become {} within {} seconds",
                if healthy { "healthy" } else { "stopped" },
                timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}
