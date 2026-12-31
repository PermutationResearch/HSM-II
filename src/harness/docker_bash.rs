//! Default `bash` tool isolation: `docker run` with the active thread workspace mounted at `/ws` (opt out via env).

use std::time::Duration;

use tokio::sync::oneshot;

const MAX_DOCKER_OUTPUT_BYTES: usize = 100 * 1024;
const DOCKER_CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// `alpine:3.20` pinned to its multi-arch index digest (verified 2026-09-30
/// by hashing the registry manifest). A tag moves under the host without
/// review; a digest cannot, so the same grant always runs the same image.
pub const PINNED_ALPINE_IMAGE: &str =
    "alpine:3.20@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc";

/// Resource and privilege bounds for every agent `bash` container. Output
/// and wall-clock are bounded elsewhere; these stop a fork bomb, a memory
/// hog, or a CPU spin from taking the host with it. The container runs as
/// the host user (see `container_user`), so it needs no capabilities at all.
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
    "ALL",
];

/// The host user the container runs as. Files the agent writes into the
/// bind-mounted workspace stay owned by the operator, and nothing in the
/// container runs as root.
fn container_user() -> String {
    #[cfg(unix)]
    {
        // SAFETY: getuid/getgid cannot fail and touch no memory.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        format!("{uid}:{gid}")
    }
    #[cfg(not(unix))]
    {
        "65534:65534".to_owned()
    }
}

/// The agent image: the pinned default, or an operator override that must
/// itself be pinned by digest. A tag-only override is refused rather than
/// silently run.
fn agent_container_image() -> Result<String, String> {
    match std::env::var("HSM_DOCKER_IMAGE") {
        Ok(image) if !image.trim().is_empty() => {
            let image = image.trim();
            if is_digest_pinned(image) {
                Ok(image.to_owned())
            } else {
                Err(format!(
                    "HSM_DOCKER_IMAGE must be pinned by digest (name@sha256:<64 hex>); refusing the mutable reference `{image}`"
                ))
            }
        }
        _ => Ok(PINNED_ALPINE_IMAGE.to_owned()),
    }
}

fn is_digest_pinned(image: &str) -> bool {
    image.rsplit_once("@sha256:").is_some_and(|(name, digest)| {
        !name.is_empty() && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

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

    let image = agent_container_image()?;
    let docker_bin = docker_binary();
    let host_root = root.to_string_lossy().to_string();
    let container_name = format!("hsm-bash-{}", uuid::Uuid::new_v4().simple());

    // A staged run copies the workspace into the container's own /tmp,
    // which the non-root user can write; the live workspace is bind-mounted.
    let container_root = if staged { "/tmp/ws" } else { "/ws" };
    let work_in_container = match working_dir {
        Some(w) => {
            let p = super::thread_workspace::resolve_tool_fs_path(w)?;
            let rel = p
                .strip_prefix(&root)
                .map_err(|_| "working_dir must be under the active thread workspace".to_string())?;
            let rel_s = rel.to_string_lossy().replace('\\', "/");
            format!("{container_root}/{}", rel_s.trim_start_matches('/'))
        }
        None => container_root.to_string(),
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
    create.args(["--user", &container_user()]);
    if staged {
        create.args([
            "-v",
            &format!("{}:/source:ro", host_root),
            "-w",
            "/tmp",
            &image,
            "sh",
            "-c",
            "mkdir -p /tmp/ws && cp -R /source/. /tmp/ws/ && cd \"$2\" && exec sh -c \"$1\"",
            "hsm-staged-shell",
            command,
            &work_in_container,
        ]);
    } else {
        // Only the workspace and a bounded scratch /tmp are writable.
        create.args([
            "--read-only",
            "--tmpfs",
            "/tmp:rw,exec,nosuid,nodev,size=512m",
        ]);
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
    // A cancellation that arrived while the container was being created wins:
    // polling the start first could already launch it.
    tokio::select! {
        biased;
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
        let user = format!("--user {}", container_user());
        for create in &creates {
            for bound in [
                "--memory 2g",
                "--pids-limit 512",
                "--cpus 2",
                "--security-opt no-new-privileges",
                "--cap-drop ALL",
                user.as_str(),
                PINNED_ALPINE_IMAGE,
            ] {
                assert!(create.contains(bound), "missing `{bound}` in: {create}");
            }
        }
        // The live run writes only the bind-mounted workspace and a bounded
        // /tmp; the staged run needs its writable layer for the copy.
        assert!(creates[0].contains("--read-only"), "{}", creates[0]);
        assert!(creates[0].contains("/ws:rw"), "{}", creates[0]);
        assert!(!creates[1].contains("--read-only"), "{}", creates[1]);
        assert!(creates[1].contains("/tmp/ws"), "{}", creates[1]);
    }

    #[test]
    fn agent_image_overrides_must_be_pinned_by_digest() {
        assert!(is_digest_pinned(PINNED_ALPINE_IMAGE));
        assert!(is_digest_pinned(
            "ghcr.io/company/runner@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc"
        ));
        for mutable in [
            "alpine:3.20",
            "alpine:latest",
            "alpine",
            "@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc",
            "alpine@sha256:not-a-digest",
        ] {
            assert!(!is_digest_pinned(mutable), "{mutable} must be refused");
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
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_container_cancelled_before_its_start_is_never_started() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let log = temp.path().join("launches");
        // Many rounds, since which of two ready futures goes first is chance.
        for _ in 0..200 {
            let mut start = tokio::process::Command::new("true");
            super::super::owned_process::record_launches(&mut start, &log);
            let (cancel_tx, mut cancel_rx) = oneshot::channel();
            cancel_tx.send(()).expect("cancel before the start");
            let result = run_docker_stage(start, Duration::from_secs(5), &mut cancel_rx).await;
            assert!(result
                .expect_err("cancellation is an error")
                .contains("cancelled"));
            tokio::time::sleep(Duration::from_millis(2)).await;
            assert_eq!(std::fs::read(&log).expect("read launch log"), b"");
        }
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
