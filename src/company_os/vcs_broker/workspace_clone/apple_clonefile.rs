//! macOS per-entry `fclonefileat(2)` copy-on-write backend.
//!
//! Apple discourages cloning an entire directory hierarchy with one
//! `clonefile(2)` call. The broker instead keeps its validated traversal and
//! uses a pinned destination-parent descriptor to clone each regular file.
//! Directory, symlink, budget, mode, and sync handling therefore remains
//! identical to the universal recursive-copy path.

#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
#[cfg(any(target_os = "macos", test))]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(any(target_os = "macos", test))]
use super::super::fs_safety::{BrokerContentBudget, copy_broker_content_tree_with};
#[cfg(any(target_os = "macos", test))]
use super::super::{direct_child_c_string, open_broker_directory};
#[cfg(any(target_os = "macos", test))]
use super::WorkspaceCloneBackend;

/// Errnos that mean the native clone primitive is unavailable for this tree.
/// macOS aliases `EOPNOTSUPP` to `ENOTSUP`, but both names are retained here to
/// make the probe-and-degrade contract explicit.
#[cfg(any(target_os = "macos", test))]
pub(super) fn apple_clonefile_errno_is_fallback(errno: libc::c_int) -> bool {
    errno == libc::ENOTSUP || errno == libc::EOPNOTSUPP || errno == libc::EXDEV
}

/// Clone each regular file through `fclonefileat(2)` while sharing the
/// broker's validated traversal. Unsupported filesystems and cross-device
/// destinations return `Ok(None)` after removing the complete partial probe;
/// all other failures are hard errors and also remove the partial tree.
#[cfg(any(target_os = "macos", test))]
pub(super) fn try_apple_clonefile_workspace_clone(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    std::fs::create_dir(destination)
        .map_err(|error| format!("VCS broker Apple clone root creation failed: {error}"))?;
    if let Err(error) =
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o700))
    {
        let _ = std::fs::remove_dir_all(destination);
        return Err(format!(
            "VCS broker Apple clone root permissions failed: {error}"
        ));
    }

    let mut budget = BrokerContentBudget::default();
    let mut unsupported = false;
    let mut cloned_files = 0usize;
    let copy_result = copy_broker_content_tree_with(
        source,
        source,
        destination,
        &mut budget,
        &mut |source_path, destination_path| {
            let destination_parent = destination_path.parent().ok_or_else(|| {
                "VCS broker Apple clone destination parent is unavailable".to_string()
            })?;
            let destination_directory =
                open_broker_directory(destination_parent, "Apple clone destination parent")?;
            let destination_name = direct_child_c_string(
                destination_path,
                destination_parent,
                "Apple clone destination file",
            )?;

            let source_file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(source_path)
                .map_err(|error| format!("VCS broker Apple clone source open failed: {error}"))?;

            // Re-resolve the path immediately before cloning and require it to
            // still identify the regular file held by the no-follow fd. The fd
            // remains authoritative if the path is renamed after this check.
            let visible = std::fs::symlink_metadata(source_path).map_err(|error| {
                format!("VCS broker Apple clone source recheck failed: {error}")
            })?;
            let retained = source_file.metadata().map_err(|error| {
                format!("VCS broker Apple clone source descriptor failed: {error}")
            })?;
            if !visible.is_file()
                || visible.file_type().is_symlink()
                || !retained.is_file()
                || visible.dev() != retained.dev()
                || visible.ino() != retained.ino()
            {
                return Err(
                    "VCS broker Apple clone source changed before it was cloned".to_string()
                );
            }

            #[cfg(target_os = "macos")]
            {
                // SAFETY: both descriptors are retained for the call and the
                // validated destination name is one NUL-terminated component.
                let result = unsafe {
                    libc::fclonefileat(
                        source_file.as_raw_fd(),
                        destination_directory.as_raw_fd(),
                        destination_name.as_ptr(),
                        0,
                    )
                };
                if result == 0 {
                    cloned_files += 1;
                    return Ok(());
                }
                let error = std::io::Error::last_os_error();
                if error
                    .raw_os_error()
                    .is_some_and(apple_clonefile_errno_is_fallback)
                {
                    unsupported = true;
                }
                Err(format!("VCS broker Apple fclonefileat failed: {error}"))
            }

            #[cfg(not(target_os = "macos"))]
            {
                // This branch exists only so the module and its errno policy
                // can be unit-tested on non-macOS hosts without linking an
                // Apple-only symbol.
                let _ = (&source_file, &destination_directory, &destination_name);
                unsupported = true;
                Err("VCS broker Apple fclonefileat is unavailable on this host".to_string())
            }
        },
    );

    match copy_result {
        Ok(()) if cloned_files > 0 => Ok(Some(WorkspaceCloneBackend::AppleClonefile)),
        Ok(()) => {
            // An empty or symlink-only tree never exercised the native clone
            // primitive, so it must not receive a native-backend receipt.
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker empty Apple clone probe cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(_) if unsupported => {
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker unsupported Apple clone cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(error) => match std::fs::remove_dir_all(destination) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!(
                "{error}; VCS broker failed Apple clone cleanup failed: {cleanup_error}"
            )),
        },
    }
}
