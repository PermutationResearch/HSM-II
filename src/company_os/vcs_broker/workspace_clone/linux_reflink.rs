//! Linux `FICLONE` copy-on-write backend for governed workspace clones.
//!
//! The validated tree walk remains owned by the broker parent. This module
//! supplies only the regular-file materializer and the platform-specific
//! probe/degrade policy, keeping the workspace-clone lifecycle readable and
//! below its production-module line budget.

#[cfg(any(target_os = "linux", test))]
use std::os::fd::AsRawFd;
#[cfg(any(target_os = "linux", test))]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(any(target_os = "linux", test))]
use std::os::unix::fs::PermissionsExt;

#[cfg(any(target_os = "linux", test))]
use super::super::{copy_broker_content_tree_with, BrokerContentBudget};
#[cfg(any(target_os = "linux", test))]
use super::WorkspaceCloneBackend;

/// Errnos that mean the filesystem does not support the requested reflink.
/// These are a probe miss and must degrade to the validated recursive copy;
/// all other failures remain hard errors.
#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_reflink_errno_is_fallback(errno: libc::c_int) -> bool {
    matches!(
        errno,
        libc::EOPNOTSUPP | libc::EXDEV | libc::ENOTTY | libc::EINVAL
    )
}

/// Probe Linux `FICLONE` on every regular file while sharing the broker's
/// budget, symlink-containment, forbidden-metadata, mode, and sync rules.
/// Unsupported filesystems return `Ok(None)` after removing the partial probe;
/// unexpected ioctl or filesystem failures are hard errors with cleanup.
#[cfg(any(target_os = "linux", test))]
pub(super) fn try_linux_reflink_workspace_clone(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    // Linux _IOW(0x94, 9, int), defined by linux/fs.h as FICLONE. Keep the
    // value local to this Linux-only implementation: this ioctl ABI is not a
    // portable Unix interface.
    const FICLONE_IOCTL: libc::c_ulong = 0x4004_9409;

    std::fs::create_dir(destination)
        .map_err(|error| format!("VCS broker Linux reflink root creation failed: {error}"))?;
    if let Err(error) =
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o700))
    {
        let _ = std::fs::remove_dir_all(destination);
        return Err(format!(
            "VCS broker Linux reflink root permissions failed: {error}"
        ));
    }

    let mut budget = BrokerContentBudget::default();
    let mut unsupported = false;
    let mut reflinked_files = 0usize;
    let copy_result = copy_broker_content_tree_with(
        source,
        source,
        destination,
        &mut budget,
        &mut |source_path, destination_path| {
            let source_file = std::fs::File::open(source_path)
                .map_err(|error| format!("VCS broker Linux reflink source open failed: {error}"))?;
            let destination_file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(destination_path)
                .map_err(|error| {
                    format!("VCS broker Linux reflink destination open failed: {error}")
                })?;
            let result = unsafe {
                libc::ioctl(
                    destination_file.as_raw_fd(),
                    FICLONE_IOCTL,
                    source_file.as_raw_fd(),
                )
            };
            if result == 0 {
                reflinked_files += 1;
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if error
                .raw_os_error()
                .is_some_and(linux_reflink_errno_is_fallback)
            {
                unsupported = true;
            }
            Err(format!("VCS broker Linux FICLONE failed: {error}"))
        },
    );

    match copy_result {
        Ok(()) if reflinked_files > 0 => Ok(Some(WorkspaceCloneBackend::LinuxReflink)),
        Ok(()) => {
            // An empty/symlink-only tree did not actually probe FICLONE. Do not
            // emit a false native-backend receipt; the ordinary copy is cheap.
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker empty Linux reflink probe cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(_) if unsupported => {
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker unsupported Linux reflink cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(error) => match std::fs::remove_dir_all(destination) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!(
                "{error}; VCS broker failed Linux reflink cleanup failed: {cleanup_error}"
            )),
        },
    }
}
