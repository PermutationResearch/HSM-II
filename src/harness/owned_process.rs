//! Owned subprocess execution with bounded output and process-group finality.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::task::JoinHandle;

const TERMINATION_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OwnedProcessError {
    Spawn(String),
    Wait(String),
    TimedOut,
    Cancelled,
    TerminationUnconfirmed(String),
    #[cfg(not(unix))]
    Unsupported(String),
}

impl std::fmt::Display for OwnedProcessError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(error) => write!(formatter, "failed to spawn owned process: {error}"),
            Self::Wait(error) => write!(formatter, "failed to wait for owned process: {error}"),
            Self::TimedOut => write!(formatter, "owned process timed out"),
            Self::Cancelled => write!(formatter, "owned process cancelled"),
            Self::TerminationUnconfirmed(error) => {
                write!(
                    formatter,
                    "owned process termination was not confirmed: {error}"
                )
            }
            #[cfg(not(unix))]
            Self::Unsupported(error) => write!(formatter, "owned process unsupported: {error}"),
        }
    }
}

async fn read_bounded<R>(mut reader: R, limit: usize) -> Result<Vec<u8>, std::io::Error>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Vec::with_capacity(limit.min(8192));
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(captured.len());
        captured.extend_from_slice(&buffer[..count.min(remaining)]);
    }
    Ok(captured)
}

#[cfg(unix)]
fn kill_process_group(process_id: u32) -> Result<(), String> {
    let process_group =
        i32::try_from(process_id).map_err(|_| format!("process id {process_id} exceeds i32"))?;
    // SAFETY: `process_group` is the child PID assigned with `process_group(0)`.
    let result = unsafe { libc::kill(-process_group, libc::SIGKILL) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error.to_string())
    }
}

#[cfg(not(unix))]
fn kill_process_group(_process_id: u32) -> Result<(), String> {
    Err("process-group termination requires a Unix host".to_string())
}

/// RAII finality guard for a child spawned with `process_group(0)`.
///
/// Interactive subprocess protocols can reuse this without routing their
/// stdio through [`run_owned_command`]. Dropping the guard kills the whole
/// group, so cancellation cannot strand descendants.
pub(crate) struct ProcessGroupGuard {
    process_id: Option<u32>,
}

impl ProcessGroupGuard {
    pub(crate) fn new(process_id: u32) -> Self {
        Self {
            process_id: Some(process_id),
        }
    }

    pub(crate) fn terminate(&mut self) -> Result<(), String> {
        let Some(process_id) = self.process_id else {
            return Ok(());
        };
        kill_process_group(process_id)?;
        self.process_id = None;
        Ok(())
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if let Some(process_id) = self.process_id.take() {
            let _ = kill_process_group(process_id);
        }
    }
}

struct AbortTaskOnDrop<T>(JoinHandle<T>);

impl<T> std::ops::Deref for AbortTaskOnDrop<T> {
    type Target = JoinHandle<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for AbortTaskOnDrop<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> Drop for AbortTaskOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct OwnedProcessCancellationGuard(Option<tokio::sync::oneshot::Sender<()>>);

impl OwnedProcessCancellationGuard {
    fn disarm(&mut self) {
        self.0.take();
    }
}

impl Drop for OwnedProcessCancellationGuard {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            let _ = cancel.send(());
        }
    }
}

async fn terminate_and_reap(
    child: &mut tokio::process::Child,
    process_id: u32,
) -> Result<(), String> {
    let group_result = kill_process_group(process_id);
    let _ = child.start_kill();
    let wait_result = tokio::time::timeout(TERMINATION_GRACE, child.wait())
        .await
        .map_err(|_| "direct child did not reap after SIGKILL".to_string())?
        .map_err(|error| format!("failed to reap direct child: {error}"));
    group_result.and(wait_result.map(|_| ()))
}

/// Run a command in a fresh process group. The returned result is final only
/// after any residual descendants in that group have been terminated.
pub(crate) async fn run_owned_command(
    command: Command,
    timeout: Duration,
    output_limit: usize,
) -> Result<(String, String, i32), OwnedProcessError> {
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let mut cancellation = OwnedProcessCancellationGuard(Some(cancel_tx));
    let supervisor = tokio::spawn(run_owned_command_inner(
        command,
        timeout,
        output_limit,
        cancel_rx,
    ));
    let result = supervisor
        .await
        .map_err(|error| OwnedProcessError::Wait(format!("supervisor failed: {error}")))?;
    cancellation.disarm();
    result
}

async fn run_owned_command_inner(
    mut command: Command,
    timeout: Duration,
    output_limit: usize,
    mut cancel: tokio::sync::oneshot::Receiver<()>,
) -> Result<(String, String, i32), OwnedProcessError> {
    #[cfg(not(unix))]
    return Err(OwnedProcessError::Unsupported(
        "process-tree finality requires a Unix process group".to_string(),
    ));

    #[cfg(unix)]
    {
        // The owner may have gone before this task got its first turn.
        if !matches!(
            cancel.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ) {
            return Err(OwnedProcessError::Cancelled);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);

        let mut child = command
            .spawn()
            .map_err(|error| OwnedProcessError::Spawn(error.to_string()))?;
        let process_id = child.id().ok_or_else(|| {
            OwnedProcessError::TerminationUnconfirmed(
                "spawned child has no operating-system process id".to_string(),
            )
        })?;
        let mut process_group = ProcessGroupGuard::new(process_id);
        let stdout = child.stdout.take().ok_or_else(|| {
            OwnedProcessError::Wait("owned child stdout pipe is unavailable".to_string())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            OwnedProcessError::Wait("owned child stderr pipe is unavailable".to_string())
        })?;
        let mut stdout_reader = AbortTaskOnDrop(tokio::spawn(read_bounded(stdout, output_limit)));
        let mut stderr_reader = AbortTaskOnDrop(tokio::spawn(read_bounded(stderr, output_limit)));

        let waited = tokio::select! {
            _ = &mut cancel => {
                let termination = terminate_and_reap(&mut child, process_id).await;
                stdout_reader.abort();
                stderr_reader.abort();
                if let Err(termination_error) = termination {
                    return Err(OwnedProcessError::TerminationUnconfirmed(termination_error));
                }
                process_group.process_id = None;
                return Err(OwnedProcessError::Cancelled);
            }
            waited = tokio::time::timeout(timeout, child.wait()) => waited,
        };
        let status = match waited {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => {
                let termination = terminate_and_reap(&mut child, process_id).await;
                stdout_reader.abort();
                stderr_reader.abort();
                if let Err(termination_error) = termination {
                    return Err(OwnedProcessError::TerminationUnconfirmed(termination_error));
                }
                process_group.process_id = None;
                return Err(OwnedProcessError::Wait(error.to_string()));
            }
            Err(_) => {
                let termination = terminate_and_reap(&mut child, process_id).await;
                stdout_reader.abort();
                stderr_reader.abort();
                if let Err(termination_error) = termination {
                    return Err(OwnedProcessError::TerminationUnconfirmed(termination_error));
                }
                process_group.process_id = None;
                return Err(OwnedProcessError::TimedOut);
            }
        };

        // A shell can exit successfully while leaving a background descendant.
        // SIGKILL the now-unowned remainder of its dedicated group before
        // admitting the direct child's status as terminal.
        process_group
            .terminate()
            .map_err(OwnedProcessError::TerminationUnconfirmed)?;

        let stdout = tokio::time::timeout(TERMINATION_GRACE, &mut *stdout_reader)
            .await
            .map_err(|_| {
                stdout_reader.abort();
                OwnedProcessError::TerminationUnconfirmed(
                    "stdout remained open after process-group termination".to_string(),
                )
            })?
            .map_err(|error| OwnedProcessError::Wait(error.to_string()))?
            .map_err(|error| OwnedProcessError::Wait(error.to_string()))?;
        let stderr = tokio::time::timeout(TERMINATION_GRACE, &mut *stderr_reader)
            .await
            .map_err(|_| {
                stderr_reader.abort();
                OwnedProcessError::TerminationUnconfirmed(
                    "stderr remained open after process-group termination".to_string(),
                )
            })?
            .map_err(|error| OwnedProcessError::Wait(error.to_string()))?
            .map_err(|error| OwnedProcessError::Wait(error.to_string()))?;

        Ok((
            String::from_utf8_lossy(&stdout).into_owned(),
            String::from_utf8_lossy(&stderr).into_owned(),
            status.code().unwrap_or(-1),
        ))
    }
}

/// Adds a byte to `log` whenever `command` is launched. The new process writes it
/// before its program begins, so no later kill can hide that it was launched.
#[cfg(all(test, unix))]
pub(crate) fn record_launches(command: &mut Command, log: &std::path::Path) {
    use std::os::fd::AsRawFd;

    let log = std::fs::File::create(log).expect("create launch log");
    // SAFETY: between fork and exec the child only calls write(2), which is
    // async-signal-safe, on a descriptor the closure keeps open.
    unsafe {
        command.pre_exec(
            move || match libc::write(log.as_raw_fd(), b"x".as_ptr().cast(), 1) {
                1 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_cancelled_before_its_first_turn_never_launches() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let log = temp.path().join("launches");
        let mut command = Command::new("true");
        record_launches(&mut command, &log);

        // This test has a single thread: the first poll queues the supervisor,
        // which cannot take its turn before the run is dropped.
        let mut run = Box::pin(run_owned_command(command, Duration::from_secs(5), 4096));
        assert!(futures_util::poll!(&mut run).is_pending());
        drop(run);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(std::fs::read(&log).expect("read launch log"), b"");
    }

    #[tokio::test]
    async fn timeout_kills_descendants_before_their_delayed_side_effect() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let marker = temp.path().join("delayed-side-effect");
        let mut command = Command::new("bash");
        command.args([
            "-c",
            &format!(
                "(sleep 0.35; printf leaked > '{}') & wait",
                marker.display()
            ),
        ]);

        let result = run_owned_command(command, Duration::from_millis(50), 4096).await;
        assert_eq!(result, Err(OwnedProcessError::TimedOut));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!marker.exists(), "timed-out descendant created a late file");
    }

    #[tokio::test]
    async fn successful_parent_cannot_leave_a_delayed_background_descendant() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let marker = temp.path().join("background-side-effect");
        let mut command = Command::new("bash");
        command.args([
            "-c",
            &format!("(sleep 0.35; printf leaked > '{}') &", marker.display()),
        ]);

        let result = run_owned_command(command, Duration::from_secs(1), 4096).await;
        assert!(
            result.is_ok(),
            "direct shell should exit normally: {result:?}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            !marker.exists(),
            "background descendant survived parent exit"
        );
    }

    #[tokio::test]
    async fn cancelling_the_runner_kills_its_entire_process_group() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let marker = temp.path().join("cancelled-side-effect");
        let pid_file = temp.path().join("direct-child-pid");
        let mut command = Command::new("bash");
        command.args([
            "-c",
            &format!(
                "printf '%s' $$ > '{}'; (sleep 0.35; printf leaked > '{}') & wait",
                pid_file.display(),
                marker.display(),
            ),
        ]);

        let runner = tokio::spawn(run_owned_command(command, Duration::from_secs(5), 4096));
        let process_id: i32 = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(raw) = std::fs::read_to_string(&pid_file) {
                    if let Ok(process_id) = raw.parse() {
                        break process_id;
                    }
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("direct child writes its pid");
        runner.abort();
        let _ = runner.await;
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                // SAFETY: signal 0 only probes whether the test child is still present.
                let present = unsafe { libc::kill(process_id, 0) } == 0;
                if !present && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("cancelled direct child is reaped");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!marker.exists(), "cancelled runner left a descendant alive");
    }
}
