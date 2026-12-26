use super::{
    EphemeralDestructionReceipt, EphemeralDestructionRequest, TtsrAdaptationCapability,
    TtsrAdapter, TtsrAdapterError, TtsrEvaluation, TtsrRoundEvidence, TtsrRoundRequest,
    TtsrSessionRequest,
};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub(super) const MAX_TTSR_REQUEST_BYTES: usize = 5 * 1024 * 1024;

/// Concrete adapter for a locally owned trainer process. The executable, not
/// Company OS, owns model-specific Student/Teacher execution and the ephemeral
/// policy state (for example a run-scoped GRPO LoRA adapter). Company OS pins
/// every input, validates every returned digest, and requires the executable's
/// destruction receipt before settlement.
///
/// Protocol: the executable is invoked with one final argument — `baseline`,
/// `adapt`, or `destroy` — and receives a single JSON request on stdin. It must
/// return exactly one JSON value on stdout matching the corresponding TTSR
/// response type. No shell is involved.
#[derive(Clone, Debug)]
pub struct OwnedTrainerProcessAdapter {
    source_executable: PathBuf,
    source_identity: TrainerExecutableIdentity,
    sealed_executable: Arc<SealedTrainerExecutable>,
    arguments: Vec<String>,
    algorithm: String,
    timeout: Duration,
    max_output_bytes: usize,
    #[cfg(test)]
    before_spawn: Option<fn()>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TrainerExecutableIdentity {
    content_digest: String,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

#[derive(Debug)]
struct SealedTrainerExecutable {
    execution_path: PathBuf,
    identity: TrainerExecutableIdentity,
    #[cfg(unix)]
    _file: File,
    // Linux execs the unlinked snapshot through `/proc/self/fd`, so nothing has
    // to keep the directory alive. Darwin cannot exec through `/dev/fd` at all —
    // the kernel refuses with EACCES even for an ordinary binary — so there the
    // sealed copy stays linked in its private 0700 directory, which therefore
    // has to outlive the adapter.
    #[cfg(any(not(unix), not(target_os = "linux")))]
    _directory: tempfile::TempDir,
}

impl SealedTrainerExecutable {
    fn current_identity(&self) -> Result<TrainerExecutableIdentity, TtsrAdapterError> {
        #[cfg(unix)]
        {
            open_file_identity(&self._file)
        }
        #[cfg(not(unix))]
        {
            executable_identity(&self.execution_path)
        }
    }
}

fn digest_open_file(file: &mut File) -> Result<String, TtsrAdapterError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be hashed"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be hashed"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be hashed"))?;
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

fn open_executable(path: &Path) -> Result<(File, TrainerExecutableIdentity), TtsrAdapterError> {
    let path_metadata = std::fs::symlink_metadata(path)
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable is unavailable"))?;
    if path.is_relative() || path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(TtsrAdapterError::new(
            "TTSR trainer must be an absolute non-symlink file",
        ));
    }
    let mut file = File::open(path)
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable is unavailable"))?;
    let file_metadata = file
        .metadata()
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable is unavailable"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if path_metadata.dev() != file_metadata.dev()
            || path_metadata.ino() != file_metadata.ino()
            || file_metadata.permissions().mode() & 0o111 == 0
        {
            return Err(TtsrAdapterError::new(
                "TTSR trainer executable identity changed",
            ));
        }
        let identity = TrainerExecutableIdentity {
            content_digest: digest_open_file(&mut file)?,
            device: file_metadata.dev(),
            inode: file_metadata.ino(),
        };
        Ok((file, identity))
    }
    #[cfg(not(unix))]
    {
        if !file_metadata.is_file() {
            return Err(TtsrAdapterError::new(
                "TTSR trainer executable identity changed",
            ));
        }
        let identity = TrainerExecutableIdentity {
            content_digest: digest_open_file(&mut file)?,
        };
        Ok((file, identity))
    }
}

fn executable_identity(path: &Path) -> Result<TrainerExecutableIdentity, TtsrAdapterError> {
    open_executable(path).map(|(_, identity)| identity)
}

fn open_file_identity(file: &File) -> Result<TrainerExecutableIdentity, TtsrAdapterError> {
    let metadata = file
        .metadata()
        .map_err(|_| TtsrAdapterError::new("TTSR sealed trainer is unavailable"))?;
    let mut reader = file
        .try_clone()
        .map_err(|_| TtsrAdapterError::new("TTSR sealed trainer is unavailable"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(TrainerExecutableIdentity {
            content_digest: digest_open_file(&mut reader)?,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Ok(TrainerExecutableIdentity {
            content_digest: digest_open_file(&mut reader)?,
        })
    }
}

fn seal_executable(
    path: &Path,
    expected_digest: Option<&str>,
) -> Result<(PathBuf, TrainerExecutableIdentity, SealedTrainerExecutable), TtsrAdapterError> {
    let (mut source, source_identity) = open_executable(path)?;
    if expected_digest.is_some_and(|expected| source_identity.content_digest != expected) {
        return Err(TtsrAdapterError::new(
            "TTSR trainer executable digest changed",
        ));
    }
    let canonical_source = path
        .canonicalize()
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable is invalid"))?;
    if executable_identity(&canonical_source)? != source_identity {
        return Err(TtsrAdapterError::new(
            "TTSR trainer executable identity changed",
        ));
    }

    let directory = tempfile::Builder::new()
        .prefix("hsm-ttsr-trainer-")
        .tempdir()
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    let sealed_path = directory.path().join("trainer");
    let mut sealed = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&sealed_path)
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    source
        .seek(SeekFrom::Start(0))
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    std::io::copy(&mut source, &mut sealed)
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    sealed
        .flush()
        .and_then(|_| sealed.sync_all())
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        sealed
            .set_permissions(std::fs::Permissions::from_mode(0o500))
            .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    }
    drop(sealed);

    let sealed_file = File::open(&sealed_path)
        .map_err(|_| TtsrAdapterError::new("TTSR trainer executable could not be sealed"))?;
    let sealed_identity = open_file_identity(&sealed_file)?;
    if sealed_identity.content_digest != source_identity.content_digest
        || executable_identity(&canonical_source)? != source_identity
    {
        return Err(TtsrAdapterError::new(
            "TTSR trainer executable changed while it was being sealed",
        ));
    }
    #[cfg(unix)]
    let sealed_executable = {
        use std::os::fd::AsRawFd;
        let descriptor = sealed_file.as_raw_fd();
        let descriptor_flags = unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
        if descriptor_flags < 0
            || unsafe {
                libc::fcntl(
                    descriptor,
                    libc::F_SETFD,
                    descriptor_flags & !libc::FD_CLOEXEC,
                )
            } != 0
        {
            return Err(TtsrAdapterError::new(
                "TTSR trainer executable descriptor could not be sealed",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::remove_file(&sealed_path).map_err(|_| {
                TtsrAdapterError::new("TTSR trainer executable snapshot could not be unlinked")
            })?;
            SealedTrainerExecutable {
                execution_path: PathBuf::from(format!("/proc/self/fd/{descriptor}")),
                identity: sealed_identity,
                _file: sealed_file,
            }
        }
        // `/dev/fd/N` is not an exec path on Darwin the way `/proc/self/fd/N` is
        // on Linux: exec through it fails with EACCES even for a real binary, so
        // unlink-then-exec left every trainer unrunnable here. Keep the snapshot
        // linked inside its private 0700 directory instead — it is still a copy
        // the caller cannot swap underneath us, which is what sealing defends.
        #[cfg(not(target_os = "linux"))]
        {
            SealedTrainerExecutable {
                execution_path: sealed_path,
                identity: sealed_identity,
                _file: sealed_file,
                _directory: directory,
            }
        }
    };
    #[cfg(not(unix))]
    let sealed_executable = SealedTrainerExecutable {
        execution_path: sealed_path,
        identity: sealed_identity,
        _directory: directory,
    };
    Ok((canonical_source, source_identity, sealed_executable))
}

impl OwnedTrainerProcessAdapter {
    pub fn new(
        executable: impl AsRef<Path>,
        arguments: Vec<String>,
        algorithm: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, TtsrAdapterError> {
        let executable = executable.as_ref();
        Self::new_with_expected_digest(executable, None, arguments, algorithm, timeout)
    }

    pub(crate) fn new_pinned(
        executable: impl AsRef<Path>,
        expected_digest: &str,
        arguments: Vec<String>,
        algorithm: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, TtsrAdapterError> {
        let executable = executable.as_ref();
        Self::new_with_expected_digest(
            executable,
            Some(expected_digest),
            arguments,
            algorithm,
            timeout,
        )
    }

    fn new_with_expected_digest(
        executable: &Path,
        expected_digest: Option<&str>,
        arguments: Vec<String>,
        algorithm: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, TtsrAdapterError> {
        let algorithm = algorithm.into();
        if algorithm.trim().is_empty()
            || algorithm.len() > 128
            || !algorithm
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
            || timeout.is_zero()
            || timeout > Duration::from_secs(6 * 60 * 60)
            || arguments.len() > 32
            || arguments.iter().any(|argument| argument.len() > 1024)
        {
            return Err(TtsrAdapterError::new(
                "TTSR trainer configuration is outside bounded policy",
            ));
        }
        let (source_executable, source_identity, sealed_executable) =
            seal_executable(executable, expected_digest)?;
        Ok(Self {
            source_executable,
            source_identity,
            sealed_executable: Arc::new(sealed_executable),
            arguments,
            algorithm,
            timeout,
            max_output_bytes: 1024 * 1024,
            #[cfg(test)]
            before_spawn: None,
        })
    }

    async fn invoke<Request, Response>(
        &self,
        operation: &str,
        request: &Request,
        workspace_root: &Path,
    ) -> Result<Response, TtsrAdapterError>
    where
        Request: Serialize + Sync,
        Response: DeserializeOwned,
    {
        let canonical_root = workspace_root
            .canonicalize()
            .map_err(|_| TtsrAdapterError::new("TTSR trainer workspace is unavailable"))?;
        if !workspace_root.is_absolute()
            || canonical_root != workspace_root
            || !std::fs::metadata(&canonical_root)
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false)
        {
            return Err(TtsrAdapterError::new(
                "TTSR trainer workspace is not a canonical directory",
            ));
        }
        let input = serde_json::to_vec(request)
            .map_err(|_| TtsrAdapterError::new("TTSR trainer request serialization failed"))?;
        if input.len() > MAX_TTSR_REQUEST_BYTES {
            return Err(TtsrAdapterError::new(
                "TTSR trainer request exceeded the bounded envelope",
            ));
        }
        let source_executable = self.source_executable.clone();
        let source_identity = self.source_identity.clone();
        let sealed_executable = self.sealed_executable.clone();
        let arguments = self.arguments.clone();
        let max_output_bytes = self.max_output_bytes;
        #[cfg(test)]
        let before_spawn = self.before_spawn;
        let process = async move {
            // The deployment path is revalidated for fail-closed drift
            // detection, but execution resolves only the private sealed copy.
            // Replacement after this check therefore cannot change the bytes
            // selected by spawn.
            if executable_identity(&source_executable)? != source_identity
                || sealed_executable.current_identity()? != sealed_executable.identity
            {
                return Err(TtsrAdapterError::new(
                    "TTSR trainer executable identity changed",
                ));
            }
            #[cfg(test)]
            if let Some(before_spawn) = before_spawn {
                before_spawn();
            }
            let mut command = Command::new(&sealed_executable.execution_path);
            command
                .args(&arguments)
                .arg(operation)
                .env_clear()
                .current_dir(&canonical_root)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            let mut child = command
                .spawn()
                .map_err(|_| TtsrAdapterError::new("TTSR trainer process could not start"))?;
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| TtsrAdapterError::new("TTSR trainer stdin is unavailable"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| TtsrAdapterError::new("TTSR trainer stdout is unavailable"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| TtsrAdapterError::new("TTSR trainer stderr is unavailable"))?;
            let write_request = async move {
                stdin
                    .write_all(&input)
                    .await
                    .map_err(|_| TtsrAdapterError::new("TTSR trainer request write failed"))?;
                stdin
                    .shutdown()
                    .await
                    .map_err(|_| TtsrAdapterError::new("TTSR trainer request close failed"))
            };
            let (write_result, status, stdout, stderr) = tokio::join!(
                write_request,
                child.wait(),
                capture_bounded(stdout, max_output_bytes),
                capture_bounded(stderr, max_output_bytes),
            );
            write_result?;
            let status =
                status.map_err(|_| TtsrAdapterError::new("TTSR trainer process wait failed"))?;
            let (stdout, stdout_exceeded) =
                stdout.map_err(|_| TtsrAdapterError::new("TTSR trainer stdout read failed"))?;
            let (_, stderr_exceeded) =
                stderr.map_err(|_| TtsrAdapterError::new("TTSR trainer stderr read failed"))?;
            if stdout_exceeded || stderr_exceeded {
                return Err(TtsrAdapterError::new(
                    "TTSR trainer output exceeded the bounded envelope",
                ));
            }
            if !status.success() {
                return Err(TtsrAdapterError::new(format!(
                    "TTSR trainer {operation} failed with status {}",
                    status
                )));
            }
            serde_json::from_slice(&stdout)
                .map_err(|_| TtsrAdapterError::new("TTSR trainer response was invalid"))
        };
        match tokio::time::timeout(self.timeout, process).await {
            Ok(result) => result,
            Err(_) => Err(TtsrAdapterError::new("TTSR trainer operation timed out")),
        }
    }
}

async fn capture_bounded<R>(mut reader: R, max_bytes: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut exceeded = false;
    let mut buffer = [0_u8; 8192];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(captured.len());
        let retained = remaining.min(read);
        captured.extend_from_slice(&buffer[..retained]);
        exceeded |= retained < read;
    }
    Ok((captured, exceeded))
}

#[async_trait]
impl TtsrAdapter for OwnedTrainerProcessAdapter {
    fn capability(&self) -> TtsrAdaptationCapability {
        TtsrAdaptationCapability::EphemeralPolicyUpdate {
            algorithm: self.algorithm.clone(),
        }
    }

    async fn evaluate_baseline(
        &self,
        request: &TtsrSessionRequest,
    ) -> Result<TtsrEvaluation, TtsrAdapterError> {
        self.invoke(
            "baseline",
            request,
            request.workspace_binding.canonical_root(),
        )
        .await
    }

    async fn adapt_round(
        &self,
        request: &TtsrRoundRequest,
    ) -> Result<TtsrRoundEvidence, TtsrAdapterError> {
        self.invoke("adapt", request, request.workspace_binding.canonical_root())
            .await
    }

    async fn destroy_ephemeral_state(
        &self,
        request: &EphemeralDestructionRequest,
    ) -> Result<EphemeralDestructionReceipt, TtsrAdapterError> {
        self.invoke(
            "destroy",
            request,
            request.workspace_binding.canonical_root(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::ttsr::{
        IsolatedWorkspaceBinding, TtsrDatasetSample, TtsrLimits, TtsrPromptBinding,
    };
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::sync::{Mutex, OnceLock};
    use uuid::Uuid;

    #[cfg(unix)]
    static SOURCE_REPLACEMENT: OnceLock<Mutex<Option<(PathBuf, PathBuf)>>> = OnceLock::new();

    #[cfg(unix)]
    fn replace_source_path_after_revalidation() {
        let (replacement, trainer) = SOURCE_REPLACEMENT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .expect("source replacement lock")
            .take()
            .expect("source replacement fixture");
        fs::rename(replacement, trainer).expect("replace approved pathname");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn replacing_approved_source_path_cannot_change_executed_bytes() {
        let fixture = tempfile::tempdir().expect("trainer fixture");
        let workspace = tempfile::tempdir().expect("workspace fixture");
        let trainer = fixture.path().join("trainer");
        let replacement = fixture.path().join("replacement");
        let held_out_digest = crate::company_os::ttsr::sha256(b"held-out");
        // The adapter writes a JSON request and closes stdin before accepting
        // the score. Both trainers must read to EOF, even on a fast runner.
        let prelude = "#!/bin/sh\nrequest=$(/bin/cat) || exit 1\n[ -n \"$request\" ] || exit 1\n";
        let approved = format!(
            "{prelude}printf '%s\\n' '{{\"snapshot_digest\":\"{held_out_digest}\",\"score\":0.25,\"evidence_digest\":\"{}\"}}'\n",
            crate::company_os::ttsr::sha256(b"approved-evidence")
        );
        let unapproved = format!(
            "{prelude}printf '%s\\n' '{{\"snapshot_digest\":\"{held_out_digest}\",\"score\":0.99,\"evidence_digest\":\"{}\"}}'\n",
            crate::company_os::ttsr::sha256(b"unapproved-evidence")
        );
        fs::write(&trainer, approved.as_bytes()).expect("approved trainer");
        fs::set_permissions(&trainer, fs::Permissions::from_mode(0o700))
            .expect("approved trainer permissions");
        let mut adapter = OwnedTrainerProcessAdapter::new_pinned(
            trainer.canonicalize().expect("canonical trainer"),
            &crate::company_os::ttsr::sha256(approved.as_bytes()),
            Vec::new(),
            "grpo_lora",
            Duration::from_secs(5),
        )
        .expect("approved adapter");

        fs::write(&replacement, unapproved.as_bytes()).expect("replacement trainer");
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700))
            .expect("replacement trainer permissions");
        *SOURCE_REPLACEMENT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .expect("source replacement lock") = Some((replacement, trainer));
        adapter.before_spawn = Some(replace_source_path_after_revalidation);

        let student_prompt = "student".to_owned();
        let teacher_prompt = "teacher".to_owned();
        let request = TtsrSessionRequest::new_with_session_id(
            Uuid::new_v4(),
            crate::company_os::ttsr::sha256(b"base-model"),
            crate::company_os::ttsr::sha256(b"training"),
            held_out_digest,
            vec![TtsrDatasetSample {
                sample_id: "training-1".to_owned(),
                content: "training".to_owned(),
                content_digest: crate::company_os::ttsr::sha256(b"training"),
            }],
            vec![TtsrDatasetSample {
                sample_id: "held-out-1".to_owned(),
                content: "held-out".to_owned(),
                content_digest: crate::company_os::ttsr::sha256(b"held-out"),
            }],
            TtsrPromptBinding {
                student_prompt_receipt_digest: crate::company_os::ttsr::sha256(
                    student_prompt.as_bytes(),
                ),
                teacher_prompt_receipt_digest: crate::company_os::ttsr::sha256(
                    teacher_prompt.as_bytes(),
                ),
                student_prompt,
                teacher_prompt,
            },
            IsolatedWorkspaceBinding::from_broker_revalidation(
                "workspace-test".to_owned(),
                workspace
                    .path()
                    .canonicalize()
                    .expect("canonical workspace"),
                crate::company_os::ttsr::sha256(b"isolation"),
                crate::company_os::ttsr::sha256(b"base-content"),
                1,
            ),
            TtsrLimits {
                max_rounds: 1,
                max_variants_per_round: 1,
                min_score_improvement: 0.1,
            },
        );

        let baseline = adapter
            .evaluate_baseline(&request)
            .await
            .expect("sealed approved trainer must execute");
        assert_eq!(baseline.score, 0.25);
    }
}
