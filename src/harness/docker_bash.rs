//! Default `bash` tool isolation: `docker run` with the active thread workspace mounted at `/ws` (opt out via env).

use std::time::Duration;

use tokio::sync::oneshot;

const MAX_DOCKER_OUTPUT_BYTES: usize = 100 * 1024;
const DOCKER_CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Resource and privilege bounds for every agent `bash` container. Output
/// and wall-clock are bounded elsewhere; these stop a fork bomb, a memory
/// hog, or a CPU spin from taking the host with it. Capabilities that the
/// bind-mounted workspace needs (file ownership and permission overrides)
/// are kept; raw sockets, device nodes, and privilege escalation are not.
const DOCKER_BASH_CONTAINMENT_ARGS: &[&str] = &[
    "--memory",
    "2g",
    "--memory-swap",
    "2g",
    "--pids-limit",
    "512",
    "--cpus",
    "2",
    "--security-opt",
    "no-new-privileges",
    "--cap-drop",
    "NET_RAW",
    "--cap-drop",
    "MKNOD",
    "--cap-drop",
    "SYS_CHROOT",
    "--cap-drop",
    "AUDIT_WRITE",
    "--cap-drop",
    "SETFCAP",
];

struct DockerCancellationGuard(Option<oneshot::Sender<()>>);

impl DockerCancellationGuard {
    fn disarm(&mut self) {
        self.0.take();
    }
}

impl Drop for DockerCancellationGuard {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            let _ = cancel.send(());
        }
    }
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

/// Prefer `docker run` for the `bash` tool when an active thread workspace exists.
///
/// - Default: **on** (set `HSM_DOCKER_BASH=0` to disable).
/// - `HSM_UNSAFE_HOST_BASH=1` disables Docker and forces host `bash` (local dev escape hatch).
pub fn docker_bash_enabled() -> bool {
    if env_truthy("HSM_UNSAFE_HOST_BASH") {
        return false;
    }
    match std::env::var("HSM_DOCKER_BASH") {
        Ok(v) => {
            let s = v.trim();
            if s.is_empty() {
                return true;
            }
            let l = s.to_ascii_lowercase();
            if l == "0" || l == "false" || l == "no" || l == "off" {
                return false;
            }
            true
        }
        Err(_) => true,
    }
}

/// Extra `docker run` network args. Default / empty: **`--network none`**. Set `HSM_DOCKER_BASH_NETWORK=bridge`
/// (or `host`, …) for egress; `default` omits `--network` (Docker daemon default).
fn docker_network_run_args() -> Vec<String> {
    let raw = std::env::var("HSM_DOCKER_BASH_NETWORK").unwrap_or_default();
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s == "none" {
        return vec!["--network".into(), "none".into()];
    }
    if s == "default" {
        return vec![];
    }
    vec!["--network".into(), raw.trim().to_string()]
}

pub async fn run_in_docker(
    command: &str,
    working_dir: Option<&str>,
    timeout: Duration,
) -> Result<(String, String, i32), String> {
    run_in_docker_with_staging(command, working_dir, timeout, false).await
}

/// Builds and tests may write only the container's disposable copy. The real
/// workspace is mounted read-only and no container artifact is auto-published.
pub async fn run_in_docker_staged(
    command: &str,
    working_dir: Option<&str>,
    timeout: Duration,
) -> Result<(String, String, i32), String> {
    run_in_docker_with_staging(command, working_dir, timeout, true).await
}

async fn run_in_docker_with_staging(
    command: &str,
    working_dir: Option<&str>,
    timeout: Duration,
    staged: bool,
) -> Result<(String, String, i32), String> {
    let root = super::thread_workspace::current_root().ok_or_else(|| {
        "Docker bash requires an active thread workspace (enable HSM_THREAD_WORKSPACE=1) or disable container wrap (HSM_DOCKER_BASH=0 / HSM_UNSAFE_HOST_BASH=1 for local dev)."
            .to_string()
    })?;

    let image = std::env::var("HSM_DOCKER_IMAGE").unwrap_or_else(|_| "alpine:3.20".into());
    let docker_bin = docker_binary();
    let host_root = root.to_string_lossy().to_string();
    let container_name = format!("hsm-bash-{}", uuid::Uuid::new_v4().simple());

    let work_in_container = match working_dir {
        Some(w) => {
            let p = super::thread_workspace::resolve_tool_fs_path(w)?;
            let rel = p
                .strip_prefix(&root)
                .map_err(|_| "working_dir must be under the active thread workspace".to_string())?;
            let rel_s = rel.to_string_lossy().replace('\\', "/");
            format!("/ws/{}", rel_s.trim_start_matches('/'))
        }
        None => "/ws".to_string(),
    };

    let mut create = tokio::process::Command::new(&docker_bin);
    create.arg("create").arg("--name").arg(&container_name);
    for a in if staged {
        vec!["--network".into(), "none".into()]
    } else {
        docker_network_run_args()
    } {
        create.arg(a);
    }
    create.args(DOCKER_BASH_CONTAINMENT_ARGS);
    if staged {
        create.args([
            "-v",
            &format!("{}:/source:ro", host_root),
            "-w",
            "/",
            &image,
            "sh",
            "-c",
            "mkdir -p /ws && cp -R /source/. /ws/ && cd \"$2\" && exec sh -c \"$1\"",
            "hsm-staged-shell",
            command,
            &work_in_container,
        ]);
    } else {
        create.args([
            "-v",
            &format!("{}:/ws:rw", host_root),
            "-w",
            &work_in_container,
            &image,
            "sh",
            "-c",
            command,
        ]);
    }

    let mut start = tokio::process::Command::new(&docker_bin);
    start.args(["start", "--attach", &container_name]);

    let (cancel_tx, cancel_rx) = oneshot::channel();
    let mut cancellation = DockerCancellationGuard(Some(cancel_tx));
    let supervisor_name = container_name.clone();
    let supervisor = tokio::spawn(async move {
        run_docker_supervisor(
            create,
            start,
            docker_bin,
            supervisor_name,
            timeout,
            cancel_rx,
        )
        .await
    });
    let result = supervisor
        .await
        .map_err(|error| format!("docker cleanup supervisor failed: {error}"))?;
    cancellation.disarm();
    result
}

fn docker_binary() -> String {
    #[cfg(test)]
    if let Ok(binary) = TEST_DOCKER_BIN.try_with(Clone::clone) {
        return binary;
    }
    std::env::var("HSM_DOCKER_BIN").unwrap_or_else(|_| "docker".into())
}

#[cfg(test)]
tokio::task_local! { static TEST_DOCKER_BIN: String; }

#[cfg(test)]
pub(crate) async fn with_docker_test_driver<F: std::future::Future>(
    binary: String,
    future: F,
) -> F::Output {
    TEST_DOCKER_BIN.scope(binary, future).await
}

async fn run_docker_supervisor(
    create: tokio::process::Command,
    start: tokio::process::Command,
    docker_bin: String,
    container_name: String,
    timeout: Duration,
    mut cancel: oneshot::Receiver<()>,
) -> Result<(String, String, i32), String> {
    // Once `docker create` has been issued, let that ownership operation reach
    // a bounded terminal result even if the caller is cancelled. Cancelling
    // the CLI mid-create can race a delayed daemon-side container creation
    // against cleanup.
    let create_result = super::owned_process::run_owned_command(
        create,
        timeout.min(DOCKER_CLEANUP_TIMEOUT),
        MAX_DOCKER_OUTPUT_BYTES,
    )
    .await
    .map_err(|error| error.to_string())
    .and_then(|(stdout, stderr, code)| {
        if code == 0 {
            Ok((stdout, stderr, code))
        } else {
            Err(format!("docker create exited {code}: {}", stderr.trim()))
        }
    });
    let execution_result = match create_result {
        Ok(_) => run_docker_stage(start, timeout, &mut cancel).await,
        Err(error) => Err(error),
    };
    let cleanup_result = force_remove_container(&docker_bin, &container_name).await;

    match (execution_result, cleanup_result) {
        (Ok(output), Ok(())) => Ok(output),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(cleanup_error)) => Err(format!(
            "docker container termination unconfirmed: {cleanup_error}"
        )),
        (Err(error), Err(cleanup_error)) => Err(format!(
            "docker execution failed ({error}); container termination unconfirmed: {cleanup_error}"
        )),
    }
}

async fn run_docker_stage(
    command: tokio::process::Command,
    timeout: Duration,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(String, String, i32), String> {
    tokio::select! {
        _ = cancel => Err("docker execution cancelled by its owner".to_string()),
        result = super::owned_process::run_owned_command(command, timeout, MAX_DOCKER_OUTPUT_BYTES) => {
            result.map_err(|error| error.to_string())
        }
    }
}

async fn force_remove_container(docker_bin: &str, container_name: &str) -> Result<(), String> {
    for attempt in 0..20 {
        let mut cleanup = tokio::process::Command::new(docker_bin);
        cleanup.args(["rm", "-f", container_name]);
        match super::owned_process::run_owned_command(
            cleanup,
            DOCKER_CLEANUP_TIMEOUT,
            MAX_DOCKER_OUTPUT_BYTES,
        )
        .await
        {
            Ok((_stdout, _stderr, 0)) => return Ok(()),
            Ok((_stdout, stderr, _code))
                if stderr.to_ascii_lowercase().contains("no such container")
                    || stderr.to_ascii_lowercase().contains("no such object") =>
            {
                if attempt == 19 {
                    return Ok(());
                }
            }
            Ok((_stdout, stderr, code)) => {
                return Err(format!("docker rm -f exited {code}: {}", stderr.trim()))
            }
            Err(error) => return Err(error.to_string()),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("docker container absence was not confirmed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_runner_owns_a_unique_name_and_forces_cleanup_on_driver_error() {
        let source = include_str!("docker_bash.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("production source");
        assert!(production.contains("--name"));
        assert!(production.contains("Uuid::new_v4"));
        assert!(production.contains("run_docker_supervisor"));
        assert!(production.contains("DockerCancellationGuard"));
        assert!(production.contains("force_remove_container(&docker_bin, &container_name)"));
        assert!(production.contains("cleanup.args([\"rm\", \"-f\", container_name])"));
        assert!(production.contains(".arg(\"create\")"));
        assert!(production.contains("start.args([\"start\", \"--attach\""));
        assert!(!production.contains(".output()"));
    }

    #[cfg(unix)]
    fn fake_docker_driver(
        temp: &tempfile::TempDir,
    ) -> (String, std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;

        let driver = temp.path().join("fake-docker");
        let log = temp.path().join("driver.log");
        let started = temp.path().join("started");
        let creating = temp.path().join("creating");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in\n  create) touch '{}'; if [ \"${{FAKE_DOCKER_CREATE_SLEEP:-0}}\" = \"1\" ]; then sleep 0.3; fi; exit 0 ;;\n  start) touch '{}'; if [ \"${{FAKE_DOCKER_SLEEP:-0}}\" = \"1\" ]; then sleep 5; fi; exit 7 ;;\n  rm) exit 0 ;;\nesac\nexit 9\n",
            log.display(),
            creating.display(),
            started.display()
        );
        std::fs::write(&driver, script).expect("write fake docker");
        let mut permissions = std::fs::metadata(&driver)
            .expect("fake docker metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&driver, permissions).expect("make fake docker executable");
        (driver.to_string_lossy().into_owned(), log, started)
    }

    #[cfg(unix)]
    fn fake_docker_commands(
        driver: &str,
        sleep: bool,
    ) -> (tokio::process::Command, tokio::process::Command) {
        let mut create = tokio::process::Command::new(driver);
        create.args(["create", "--name", "test-container"]);
        let mut start = tokio::process::Command::new(driver);
        start.args(["start", "--attach", "test-container"]);
        if sleep {
            start.env("FAKE_DOCKER_SLEEP", "1");
        }
        (create, start)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_containers_are_created_with_resource_and_privilege_bounds() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let workspace = tempfile::tempdir().expect("workspace");
        let (driver, log, _started) = fake_docker_driver(&temp);
        for staged in [false, true] {
            let _ = super::super::thread_workspace::with_tool_workspace_root(
                workspace.path().to_path_buf(),
                with_docker_test_driver(
                    driver.clone(),
                    run_in_docker_with_staging("true", None, Duration::from_secs(2), staged),
                ),
            )
            .await;
        }
        let calls = std::fs::read_to_string(log).expect("read driver log");
        let creates: Vec<&str> = calls
            .lines()
            .filter(|line| line.starts_with("create "))
            .collect();
        assert_eq!(creates.len(), 2, "{calls}");
        for create in creates {
            for bound in [
                "--memory 2g",
                "--pids-limit 512",
                "--cpus 2",
                "--security-opt no-new-privileges",
                "--cap-drop NET_RAW",
            ] {
                assert!(create.contains(bound), "missing `{bound}` in: {create}");
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nonzero_docker_driver_exit_still_force_removes_the_owned_container() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let (driver, log, _started) = fake_docker_driver(&temp);
        let (create, start) = fake_docker_commands(&driver, false);
        let (_cancel_tx, cancel_rx) = oneshot::channel();

        let result = run_docker_supervisor(
            create,
            start,
            driver,
            "test-container".to_string(),
            Duration::from_secs(2),
            cancel_rx,
        )
        .await;
        assert_eq!(result.expect("cleanup confirmed").2, 7);
        let calls = std::fs::read_to_string(log).expect("read driver log");
        assert!(calls.contains("rm -f test-container"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_supervisor_force_removes_the_owned_container() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let (driver, log, started) = fake_docker_driver(&temp);
        let (create, start) = fake_docker_commands(&driver, true);
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let supervisor = tokio::spawn(run_docker_supervisor(
            create,
            start,
            driver,
            "test-container".to_string(),
            Duration::from_secs(10),
            cancel_rx,
        ));

        tokio::time::timeout(Duration::from_secs(2), async {
            while !started.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("fake container starts");
        cancel_tx.send(()).expect("cancel supervisor");
        let result = supervisor.await.expect("supervisor joins");
        assert!(result
            .expect_err("cancellation is an error")
            .contains("cancelled"));
        let calls = std::fs::read_to_string(log).expect("read driver log");
        assert!(calls.contains("rm -f test-container"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_during_create_waits_for_ownership_before_cleanup() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let (driver, log, _started) = fake_docker_driver(&temp);
        let (mut create, start) = fake_docker_commands(&driver, false);
        create.env("FAKE_DOCKER_CREATE_SLEEP", "1");
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let supervisor = tokio::spawn(run_docker_supervisor(
            create,
            start,
            driver,
            "test-container".to_string(),
            Duration::from_secs(10),
            cancel_rx,
        ));

        let creating = temp.path().join("creating");
        tokio::time::timeout(Duration::from_secs(2), async {
            while !creating.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("fake create begins");
        cancel_tx.send(()).expect("cancel supervisor");
        let result = supervisor.await.expect("supervisor joins");
        assert!(result
            .expect_err("cancellation is an error")
            .contains("cancelled"));
        let calls = std::fs::read_to_string(log).expect("read driver log");
        assert!(calls.contains("create --name test-container"));
        assert!(!calls.contains("start --attach test-container"));
        assert!(calls.contains("rm -f test-container"));
    }
}
