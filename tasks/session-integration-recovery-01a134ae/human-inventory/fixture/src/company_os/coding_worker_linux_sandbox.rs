//! Linux command construction for the hardened native coding-worker tier.
//!
//! The existing executor helper owns ELF pinning, Landlock and seccomp. This
//! host adapter supplies admission identities and system runtime reads only;
//! it never executes an untrusted binary to discover dependencies.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

fn validate_launcher(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Linux sandbox launcher must be an absolute path".into());
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("Linux sandbox launcher {}: {error}", path.display()))?;
    let metadata = canonical
        .metadata()
        .map_err(|error| format!("Linux sandbox launcher metadata: {error}"))?;
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.mode() & 0o111 == 0
        || metadata.mode() & 0o6022 != 0
        || (metadata.uid() != 0 && metadata.uid() != uid)
    {
        return Err("Linux sandbox launcher must be a regular executable owned by root/current uid, without set-id or group/world write permissions".into());
    }
    Ok(canonical)
}

fn launcher() -> Result<PathBuf, String> {
    if let Some(configured) = std::env::var_os("HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER") {
        return validate_launcher(Path::new(&configured));
    }
    // A single known package location; never use a request-controlled PATH.
    validate_launcher(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("services/executor/dist/hsm-executor-linux-sandbox"),
    )
}

pub(super) fn command(
    executable: &Path,
    args: &[String],
    workspace: &Path,
) -> Result<tokio::process::Command, String> {
    let launcher = launcher()?;
    let workspace = workspace
        .canonicalize()
        .map_err(|error| format!("coding-worker Linux workspace: {error}"))?;
    let executable = executable
        .canonicalize()
        .map_err(|error| format!("coding-worker Linux executable: {error}"))?;
    let workspace_metadata = workspace
        .metadata()
        .map_err(|error| format!("coding-worker Linux workspace metadata: {error}"))?;
    let entry_metadata = executable
        .metadata()
        .map_err(|error| format!("coding-worker Linux executable metadata: {error}"))?;
    if !workspace_metadata.is_dir() || !entry_metadata.is_file() {
        return Err(
            "coding-worker Linux requires a workspace directory and executable file".into(),
        );
    }
    let mut command = tokio::process::Command::new(launcher);
    command
        .arg("--workspace-root")
        .arg(&workspace)
        .arg("--workspace-device")
        .arg(workspace_metadata.dev().to_string())
        .arg("--workspace-inode")
        .arg(workspace_metadata.ino().to_string())
        .arg("--entry-file")
        .arg(&executable)
        .arg("--entry-device")
        .arg(entry_metadata.dev().to_string())
        .arg("--entry-inode")
        .arg(entry_metadata.ino().to_string())
        .arg("--profile")
        .arg("coding-worker");

    let mut roots = BTreeSet::new();
    for root in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
        let Ok(canonical) = Path::new(root).canonicalize() else {
            continue;
        };
        let metadata = canonical
            .metadata()
            .map_err(|error| format!("coding-worker Linux runtime root: {error}"))?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(format!(
                "untrusted system library root {}",
                canonical.display()
            ));
        }
        roots.insert(canonical);
    }
    for root in roots {
        command.arg("--runtime-read-root").arg(root);
    }
    for file in [
        "/etc/ld.so.cache",
        "/etc/localtime",
        "/dev/null",
        "/dev/urandom",
    ] {
        if let Ok(canonical) = Path::new(file).canonicalize() {
            command.arg("--runtime-file").arg(canonical);
        }
    }
    command.arg("--").arg(executable).args(args);
    Ok(command)
}
