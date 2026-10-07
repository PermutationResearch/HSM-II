//! Compatibility adapter for familiar local shell editing workflows.
//!
//! Bash is deliberately not an executable-plan instruction.  This adapter
//! runs a statically admitted command in an isolated recursive COW/fallback
//! clone and emits *proposed* WorkspaceEffect operations from the resulting
//! tree.  It never publishes those operations and never treats a before/after
//! snapshot as syscall-level write-set proof.

use company_os_run_capability::shell_effect::{classify, ShellClassification, ShellEffect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use uuid::Uuid;
use walkdir::WalkDir;

#[allow(deprecated)]
use super::cow_workspace::{provision_clone, CowForce};
use hsm_api_contract::WorkspaceEffectOperation;

const MAX_SHELL_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_PROPOSED_FILE_BYTES: u64 = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(target_os = "macos")]
const SANDBOX_PATH: &str = "/usr/bin/sandbox-exec";
#[cfg(target_os = "macos")]
const SHELL_PATH: &str = "/bin/bash";
const SANDBOX_COMMAND_PATH: &str = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";

/// The compatibility profile permits only familiar local text/file commands.
/// The macOS sandbox repeats this allowlist as concrete executable paths, so
/// shell syntax such as `find -exec sh` or an `awk system(...)` call cannot
/// escape through a process spawned by an otherwise admitted program.
const LOCAL_PROGRAMS: &[&str] = &[
    "sed", "awk", "gawk", "cat", "head", "tail", "grep", "rg", "printf", "echo", "tr", "cut",
    "sort", "uniq", "tee", "rm", "rmdir", "mv", "cp", "touch", "mkdir", "chmod", "find", "pwd",
    "ls", "diff", "cmp", "true", "false", "test", "[",
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CowShellRefusalCode {
    EmptyCommand,
    UnknownShell,
    UnsafeShellConstruct,
    ExternalProgram,
    AbsolutePath,
    Traversal,
    UnsupportedFilesystemEntry,
    DirectoryMetadataUnsupported,
    DirectoryDeletion,
    BinaryFile,
    OutputLimit,
    Timeout,
    ProcessSpawnFailed,
    NonZeroExit,
    Provisioning,
    SandboxUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CowShellRefusal {
    pub code: CowShellRefusalCode,
    pub message: String,
}

impl std::fmt::Display for CowShellRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for CowShellRefusal {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CowShellPreflight {
    pub classification: ShellClassification,
    pub admitted: bool,
    pub refusal: Option<CowShellRefusalCode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CowShellProposal {
    pub source: String,
    pub staging: String,
    pub strategy: String,
    pub command_digest: String,
    pub operations: Vec<WorkspaceEffectOperation>,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Debug)]
pub struct CowShellSession {
    pub proposal: CowShellProposal,
    pub staging_path: PathBuf,
}

impl CowShellSession {
    /// Explicit cleanup for callers that do not need to inspect the staged
    /// tree after receiving the proposal.
    pub fn cleanup(self) -> Result<(), std::io::Error> {
        std::fs::remove_dir_all(self.staging_path)
    }
}

/// Strict static admission. Unknown parse forms and programs with network,
/// process, package-manager, or repository-publication authority are refused.
pub fn preflight(command: &str) -> Result<CowShellPreflight, CowShellRefusal> {
    let classification = classify(command);
    if command.trim().is_empty() {
        return Err(refusal(
            CowShellRefusalCode::EmptyCommand,
            "shell command is empty",
        ));
    }
    if matches!(classification.effect, ShellEffect::Unknown) {
        return Err(refusal(
            CowShellRefusalCode::UnknownShell,
            format!(
                "shell form is not statically classifiable: {}",
                classification.reason_code
            ),
        ));
    }
    // The read-only classifier calls `sed -i` a forbidden flag because it
    // writes. That is exactly the point of a COW compatibility session: its
    // write stays in the isolated stage and is later lowered to typed effects.
    // Keep process-spawning/destructive flags refused; the exception is
    // deliberately narrow rather than treating every mutating classification
    // as a safe shell-language feature.
    if classification.reason_code.starts_with("forbidden_flag:")
        && !matches!(
            classification.reason_code.as_str(),
            "forbidden_flag:sed -i" | "forbidden_flag:sed --in-place"
        )
    {
        return Err(refusal(
            CowShellRefusalCode::UnsafeShellConstruct,
            format!(
                "shell construct is unsafe for staged compatibility mode: {}",
                classification.reason_code
            ),
        ));
    }
    if command.chars().any(char::is_control) {
        return Err(refusal(
            CowShellRefusalCode::UnknownShell,
            "control characters are not admitted in shell compatibility mode",
        ));
    }
    for token in command.split_whitespace() {
        let unquoted = token.trim_matches(|character| matches!(character, '\'' | '"'));
        if unquoted.starts_with('/') {
            return Err(refusal(
                CowShellRefusalCode::AbsolutePath,
                format!("absolute path {unquoted:?} is outside the staged workspace"),
            ));
        }
        if unquoted.split('/').any(|segment| segment == "..") {
            return Err(refusal(
                CowShellRefusalCode::Traversal,
                format!("path traversal token {unquoted:?} is not admitted"),
            ));
        }
    }
    if let Some(program) = classification
        .programs
        .iter()
        .find(|program| !LOCAL_PROGRAMS.contains(&program.as_str()))
    {
        return Err(refusal(
            CowShellRefusalCode::ExternalProgram,
            format!("program {program:?} is not admitted in a staged shell"),
        ));
    }
    Ok(CowShellPreflight {
        classification,
        admitted: true,
        refusal: None,
    })
}

/// Provision a private staged clone, run the admitted command, and diff the
/// clone into proposed typed operations. The source workspace is never
/// modified by this function.
#[allow(deprecated)]
pub async fn run_staged_shell(
    governed_root: &Path,
    source: &Path,
    command: &str,
) -> Result<CowShellSession, CowShellRefusal> {
    run_staged_shell_with_limits(governed_root, source, command, DEFAULT_TIMEOUT).await
}

#[allow(deprecated)]
pub async fn run_staged_shell_with_limits(
    governed_root: &Path,
    source: &Path,
    command: &str,
    timeout: Duration,
) -> Result<CowShellSession, CowShellRefusal> {
    preflight(command)?;
    // The compatibility shell is not allowed to begin with a symlink or
    // special-file escape already present in the source. Validate again after
    // cloning to close the source-to-stage race before shell code receives a
    // writable current directory.
    let source_real = source.canonicalize().map_err(|error| {
        refusal(
            CowShellRefusalCode::Provisioning,
            format!("source workspace is not canonicalizable: {error}"),
        )
    })?;
    validate_safe_tree(&source_real)?;
    let destination = governed_root.join(format!(".hsm-cow-shell-{}", Uuid::new_v4()));
    let provisioned = provision_clone(governed_root, source, &destination, CowForce::Auto)
        .map_err(|error| refusal(CowShellRefusalCode::Provisioning, error.to_string()))?;
    let staging_path = provisioned.destination.clone();
    if let Err(error) = validate_safe_tree(&staging_path) {
        cleanup_staging(&staging_path);
        return Err(error);
    }
    let mut child = match sandboxed_staged_shell_command(&staging_path, command) {
        Ok(command) => command,
        Err(error) => {
            cleanup_staging(&staging_path);
            return Err(error);
        }
    };
    child
        .arg("--noprofile")
        .arg("--norc")
        .arg("-c")
        .arg(command)
        .current_dir(&staging_path)
        .env_clear()
        .env("HOME", &staging_path)
        .env("TMPDIR", staging_path.join(".tmp"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .env("PATH", SANDBOX_COMMAND_PATH)
        .kill_on_drop(true);
    std::fs::create_dir_all(staging_path.join(".tmp")).map_err(|error| {
        cleanup_staging(&staging_path);
        refusal(CowShellRefusalCode::Provisioning, error.to_string())
    })?;
    let output = match tokio::time::timeout(timeout, child.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            // child.output() itself returned an I/O error (spawn/wait failure), not a
            // completed process with a non-zero exit status; keep that distinct from
            // the real NonZeroExit case below.
            cleanup_staging(&staging_path);
            return Err(refusal(
                CowShellRefusalCode::ProcessSpawnFailed,
                error.to_string(),
            ));
        }
        Err(_) => {
            cleanup_staging(&staging_path);
            return Err(refusal(
                CowShellRefusalCode::Timeout,
                "staged shell exceeded its timeout",
            ));
        }
    };
    if output.stdout.len() + output.stderr.len() > MAX_SHELL_OUTPUT_BYTES {
        cleanup_staging(&staging_path);
        return Err(refusal(
            CowShellRefusalCode::OutputLimit,
            "staged shell output exceeded its limit",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        cleanup_staging(&staging_path);
        return Err(refusal(
            CowShellRefusalCode::NonZeroExit,
            format!("staged shell exited with {}: {}", output.status, stderr),
        ));
    }
    let operations = match diff_workspace(source, &staging_path) {
        Ok(operations) => operations,
        Err(error) => {
            cleanup_staging(&staging_path);
            return Err(error);
        }
    };
    let strategy = provisioned.strategy.label().to_owned();
    Ok(CowShellSession {
        proposal: CowShellProposal {
            source: source.display().to_string(),
            staging: staging_path.display().to_string(),
            strategy,
            command_digest: canonical_command_digest(command),
            operations,
            stdout,
            stderr,
            exit_code: output.status.code().unwrap_or(-1),
        },
        staging_path,
    })
}

/// Build the OS process boundary for the compatibility shell.  A COW clone
/// alone is not a sandbox: shell builtins and escaped child processes would
/// otherwise retain ambient host/network authority.  The current native
/// implementation is macOS Seatbelt; other platforms fail closed until they
/// expose an equivalent configured launcher.
fn sandboxed_staged_shell_command(
    staging_path: &Path,
    _command: &str,
) -> Result<Command, CowShellRefusal> {
    #[cfg(target_os = "macos")]
    {
        let sandbox = Path::new(SANDBOX_PATH);
        if !sandbox.is_file() {
            return Err(refusal(
                CowShellRefusalCode::SandboxUnavailable,
                "macOS sandbox-exec is unavailable for the staged shell",
            ));
        }
        let staging_root = staging_path.canonicalize().map_err(|error| {
            refusal(
                CowShellRefusalCode::Provisioning,
                format!("staging workspace is not canonicalizable: {error}"),
            )
        })?;
        if !staging_root.is_dir() {
            return Err(refusal(
                CowShellRefusalCode::Provisioning,
                "staging workspace is not a directory",
            ));
        }
        let shell = Path::new(SHELL_PATH).canonicalize().map_err(|error| {
            refusal(
                CowShellRefusalCode::SandboxUnavailable,
                format!("staged shell is unavailable: {error}"),
            )
        })?;
        let executables = admitted_executable_paths();
        let mut traversal = BTreeSet::new();
        traversal.extend(staging_root.ancestors().skip(1).map(Path::to_path_buf));
        traversal.extend(shell.ancestors().skip(1).map(Path::to_path_buf));
        for executable in &executables {
            traversal.extend(executable.ancestors().skip(1).map(Path::to_path_buf));
        }
        let traversal_rules = traversal
            .iter()
            .map(|path| {
                seatbelt_path(path).map(|path| format!("(allow file-read* (literal \"{path}\"))"))
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(" ");
        let exec_rules = executables
            .iter()
            .map(|path| seatbelt_path(path).map(|path| format!("(literal \"{path}\")")))
            .collect::<Result<Vec<_>, _>>()?
            .join(" ");
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow sysctl-read) (allow process-fork) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library\") \
               (subpath \"/opt/homebrew\") (subpath \"/usr/local\") \
               (subpath \"/private/etc\") (subpath \"/private/var/db\") \
               (subpath \"/dev\")) \
             (allow file-read* file-write* (subpath \"{}\")) \
             {} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{}\") {}) \
             (deny network*)",
            seatbelt_path(&staging_root)?,
            traversal_rules,
            seatbelt_path(&shell)?,
            exec_rules,
        );
        let mut command = Command::new(sandbox);
        command.arg("-p").arg(profile).arg(shell);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = staging_path;
        Err(refusal(
            CowShellRefusalCode::SandboxUnavailable,
            "staged shell execution requires a configured native process sandbox on this platform",
        ))
    }
}

#[cfg(target_os = "macos")]
fn admitted_executable_paths() -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    for program in LOCAL_PROGRAMS {
        let resolved = SANDBOX_COMMAND_PATH
            .split(':')
            .map(|prefix| Path::new(prefix).join(program))
            .find_map(|candidate| candidate.canonicalize().ok().filter(|path| path.is_file()));
        if let Some(path) = resolved {
            paths.insert(path);
        }
    }
    paths
}

#[cfg(target_os = "macos")]
fn seatbelt_path(path: &Path) -> Result<String, CowShellRefusal> {
    let value = path.to_str().ok_or_else(|| {
        refusal(
            CowShellRefusalCode::Provisioning,
            "sandbox paths must be valid UTF-8",
        )
    })?;
    if value.chars().any(char::is_control) {
        return Err(refusal(
            CowShellRefusalCode::Provisioning,
            "sandbox paths may not contain control characters",
        ));
    }
    Ok(value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Refuse source/staging entries that could redirect a shell write beyond the
/// staged clone.  We intentionally inspect metadata without following links.
fn validate_safe_tree(root: &Path) -> Result<(), CowShellRefusal> {
    for item in WalkDir::new(root).follow_links(false) {
        let item = item.map_err(|error| {
            refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                error.to_string(),
            )
        })?;
        let metadata = item.path().symlink_metadata().map_err(|error| {
            refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                error.to_string(),
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                format!(
                    "symlink {} is not admitted in a staged shell",
                    item.path().display()
                ),
            ));
        }
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                format!(
                    "special filesystem entry {} is not admitted",
                    item.path().display()
                ),
            ));
        }
    }
    Ok(())
}

fn diff_workspace(
    source: &Path,
    staging: &Path,
) -> Result<Vec<WorkspaceEffectOperation>, CowShellRefusal> {
    let mut before = collect_tree(source)?;
    // The staging clone lives under the governed root for containment. When
    // the source is that root, the clone is a new directory visible in the
    // source tree but is adapter-owned state, not a proposed user deletion.
    if let (Ok(source_root), Ok(staging_root)) = (source.canonicalize(), staging.canonicalize()) {
        if let Ok(relative) = staging_root.strip_prefix(&source_root) {
            let prefix = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            before.retain(|path, _| path != &prefix && !path.starts_with(&format!("{prefix}/")));
        }
    }
    let after = collect_tree(staging)?;
    let mut operations = Vec::new();

    for (path, entry) in &after {
        if let Entry::Directory { mode } = entry {
            match before.get(path) {
                None => {
                    operations.push(WorkspaceEffectOperation::Mkdir { path: path.clone() });
                }
                Some(Entry::Directory { mode: old_mode }) if mode != old_mode => {
                    // File metadata is a fenced descriptor operation. Directory
                    // metadata is deliberately deferred until it has an equally
                    // safe executor, so never lower `chmod dir` into a
                    // path-level effect that only appears governed.
                    return Err(refusal(
                        CowShellRefusalCode::DirectoryMetadataUnsupported,
                        format!(
                            "directory mode changed at {path}; staged shell cannot propose directory metadata"
                        ),
                    ));
                }
                Some(Entry::Directory { .. }) => {}
                Some(_) => {
                    return Err(refusal(
                        CowShellRefusalCode::UnsupportedFilesystemEntry,
                        format!("file/directory collision at {path}"),
                    ));
                }
            }
        }
    }
    // Parent directories must be published before child writes.
    operations.sort_by_key(|operation| match operation {
        WorkspaceEffectOperation::Mkdir { path } => (0u8, path.matches('/').count(), path.clone()),
        _ => (1u8, 0, operation_path(operation).to_owned()),
    });

    for (path, entry) in &after {
        let Entry::File { bytes, mode } = entry else {
            continue;
        };
        if bytes.len() as u64 > MAX_PROPOSED_FILE_BYTES {
            return Err(refusal(
                CowShellRefusalCode::OutputLimit,
                format!("staged file {path} exceeds proposal limit"),
            ));
        }
        let old = before.get(path);
        let old_bytes = match old {
            Some(Entry::File { bytes, .. }) => Some(bytes),
            Some(Entry::Directory { .. }) => {
                return Err(refusal(
                    CowShellRefusalCode::UnsupportedFilesystemEntry,
                    format!("file/directory collision at {path}"),
                ));
            }
            None => None,
        };
        if old_bytes != Some(bytes) {
            let content = String::from_utf8(bytes.clone()).map_err(|_| {
                refusal(
                    CowShellRefusalCode::BinaryFile,
                    format!("binary staged file {path} cannot lower to text Write"),
                )
            })?;
            operations.push(WorkspaceEffectOperation::Write {
                path: path.clone(),
                content,
                expected_file_digest: old_bytes.map(|bytes| hsm_hashline::file_digest(bytes)),
            });
            if old.is_none() {
                operations.push(WorkspaceEffectOperation::SetMetadata {
                    path: path.clone(),
                    expected_file_digest: Some(hsm_hashline::file_digest(bytes)),
                    unix_mode: Some(*mode),
                });
            }
        }
        if let Some(Entry::File { mode: old_mode, .. }) = old {
            if old_mode != mode {
                let expected_digest = if old_bytes == Some(bytes) {
                    hsm_hashline::file_digest(old_bytes.expect("file bytes"))
                } else {
                    hsm_hashline::file_digest(bytes)
                };
                operations.push(WorkspaceEffectOperation::SetMetadata {
                    path: path.clone(),
                    expected_file_digest: Some(expected_digest),
                    unix_mode: Some(*mode),
                });
            }
        }
    }
    for (path, entry) in &before {
        match (entry, after.get(path)) {
            (Entry::File { bytes, .. }, None) => {
                operations.push(WorkspaceEffectOperation::Delete {
                    path: path.clone(),
                    expected_file_digest: hsm_hashline::file_digest(bytes),
                })
            }
            (Entry::Directory { .. }, None) => {
                return Err(refusal(
                    CowShellRefusalCode::DirectoryDeletion,
                    format!("directory deletion at {path} is not lowered automatically"),
                ));
            }
            (Entry::File { .. }, Some(Entry::Directory { .. }))
            | (Entry::Directory { .. }, Some(Entry::File { .. })) => {
                return Err(refusal(
                    CowShellRefusalCode::UnsupportedFilesystemEntry,
                    format!("file/directory collision at {path}"),
                ));
            }
            _ => {}
        }
    }
    Ok(operations)
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Entry {
    File { bytes: Vec<u8>, mode: u32 },
    Directory { mode: u32 },
}

fn collect_tree(root: &Path) -> Result<BTreeMap<String, Entry>, CowShellRefusal> {
    let mut entries = BTreeMap::new();
    for item in WalkDir::new(root).follow_links(false) {
        let item = item.map_err(|error| {
            refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                error.to_string(),
            )
        })?;
        if item.path() == root {
            continue;
        }
        let relative = item
            .path()
            .strip_prefix(root)
            .map_err(|error| {
                refusal(
                    CowShellRefusalCode::UnsupportedFilesystemEntry,
                    error.to_string(),
                )
            })?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        // Adapter-private scratch is outside the proposed workspace effect
        // set. It is created before the command and is never published.
        if relative == ".tmp" || relative.starts_with(".tmp/") {
            continue;
        }
        let metadata = item.path().symlink_metadata().map_err(|error| {
            refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                error.to_string(),
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                format!("symlink {relative} is not staged"),
            ));
        }
        #[cfg(unix)]
        let mode = std::os::unix::fs::MetadataExt::mode(&metadata) & 0o7777;
        #[cfg(not(unix))]
        let mode = 0;
        if metadata.is_dir() {
            entries.insert(relative, Entry::Directory { mode });
        } else if metadata.is_file() {
            let bytes = std::fs::read(item.path()).map_err(|error| {
                refusal(
                    CowShellRefusalCode::UnsupportedFilesystemEntry,
                    error.to_string(),
                )
            })?;
            entries.insert(relative, Entry::File { bytes, mode });
        } else {
            return Err(refusal(
                CowShellRefusalCode::UnsupportedFilesystemEntry,
                format!("special file {relative} is not staged"),
            ));
        }
    }
    Ok(entries)
}

fn operation_path(operation: &WorkspaceEffectOperation) -> &str {
    match operation {
        WorkspaceEffectOperation::Read { path }
        | WorkspaceEffectOperation::Stat { path }
        | WorkspaceEffectOperation::Write { path, .. }
        | WorkspaceEffectOperation::Patch { path, .. }
        | WorkspaceEffectOperation::Delete { path, .. }
        | WorkspaceEffectOperation::Mkdir { path }
        | WorkspaceEffectOperation::SetMetadata { path, .. } => path,
        WorkspaceEffectOperation::Rename { from_path, .. } => from_path,
    }
}

fn canonical_command_digest(command: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(command.as_bytes()))
}

fn refusal(code: CowShellRefusalCode, message: impl Into<String>) -> CowShellRefusal {
    CowShellRefusal {
        code,
        message: message.into(),
    }
}

fn cleanup_staging(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_admits_local_sed_and_rejects_network_or_unknown_forms() {
        assert!(preflight("sed -i 's/old/new/' file.txt").is_ok());
        assert_eq!(
            preflight("curl https://example.invalid").unwrap_err().code,
            CowShellRefusalCode::ExternalProgram
        );
        assert_eq!(
            preflight("$(unknown)").unwrap_err().code,
            CowShellRefusalCode::UnknownShell
        );
        assert_eq!(
            preflight("find . -delete").unwrap_err().code,
            CowShellRefusalCode::UnsafeShellConstruct
        );
    }

    #[test]
    fn diff_lowers_text_changes_and_deletes_to_typed_operations() {
        let source = tempfile::tempdir().unwrap();
        let staged = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.txt"), "old").unwrap();
        std::fs::write(staged.path().join("a.txt"), "new").unwrap();
        std::fs::write(source.path().join("gone.txt"), "gone").unwrap();
        let operations = diff_workspace(source.path(), staged.path()).unwrap();
        assert!(operations.iter().any(|operation| matches!(operation, WorkspaceEffectOperation::Write { path, .. } if path == "a.txt")));
        assert!(operations.iter().any(|operation| matches!(operation, WorkspaceEffectOperation::Delete { path, .. } if path == "gone.txt")));
    }

    #[cfg(unix)]
    #[test]
    fn diff_lowers_new_file_mode_as_a_separate_metadata_effect() {
        use std::os::unix::fs::PermissionsExt;

        let source = tempfile::tempdir().unwrap();
        let staged = tempfile::tempdir().unwrap();
        let file = staged.path().join("script.sh");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let operations = diff_workspace(source.path(), staged.path()).unwrap();
        assert!(operations.iter().any(|operation| matches!(
            operation,
            WorkspaceEffectOperation::SetMetadata {
                path,
                unix_mode: Some(0o755),
                ..
            } if path == "script.sh"
        )));
    }

    #[test]
    fn diff_ignores_the_adapter_clone_when_it_is_nested_in_the_source_root() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), "old").unwrap();
        let staging = root.path().join(".hsm-cow-shell-stage");
        std::fs::create_dir(&staging).unwrap();
        std::fs::write(staging.join("a.txt"), "new").unwrap();
        let operations = diff_workspace(root.path(), &staging).unwrap();
        assert!(operations.iter().any(|operation| matches!(
            operation,
            WorkspaceEffectOperation::Write { path, .. } if path == "a.txt"
        )));
        assert!(!operations
            .iter()
            .any(|operation| { operation_path(operation).starts_with(".hsm-cow-shell-stage/") }));
    }

    #[cfg(unix)]
    #[test]
    fn staged_shell_refuses_a_source_tree_with_a_symlink() {
        let source = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), source.path().join("escape")).unwrap();

        let error = validate_safe_tree(source.path())
            .expect_err("a symlink must not be handed to a writable staged shell");
        assert_eq!(error.code, CowShellRefusalCode::UnsupportedFilesystemEntry);
    }

    #[cfg(unix)]
    #[test]
    fn diff_refuses_directory_mode_changes_until_directory_metadata_is_safe() {
        use std::os::unix::fs::PermissionsExt;

        let source = tempfile::tempdir().unwrap();
        let staged = tempfile::tempdir().unwrap();
        std::fs::create_dir(source.path().join("generated")).unwrap();
        std::fs::create_dir(staged.path().join("generated")).unwrap();
        std::fs::set_permissions(
            staged.path().join("generated"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();

        let error = diff_workspace(source.path(), staged.path())
            .expect_err("directory chmod must not lower to an unsafe path effect");
        assert_eq!(
            error.code,
            CowShellRefusalCode::DirectoryMetadataUnsupported
        );
    }
}
