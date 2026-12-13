//! Filesystem primitives that stay correct against a hostile tree.
//!
//! WHY THIS IS ITS OWN MODULE. The broker runs privileged and reads trees an
//! agent can write. Every function here exists because the obvious `std` call
//! is unsafe in that setting: `Path`-based opens re-resolve the path on each
//! syscall, so anything checked by name can be swapped between the check and
//! the use. These take a parent descriptor and a single component, verify the
//! identity of what they actually opened, and refuse anything that leaves the
//! tree.
//!
//! INVARIANTS THIS MODULE OWNS:
//!   * A descriptor is only trusted after `verify_opened_identity` confirms the
//!     `(dev, ino)` of the open fd matches what was expected — never the name.
//!   * `O_NOFOLLOW` on every open, so a symlink swapped in is an error rather
//!     than a redirect.
//!   * Symlinks inside copied content must resolve within the content root;
//!     absolute and parent-escaping targets are rejected, not normalized.
//!   * Content copies are bounded by entry count and byte total before any
//!     write, so a hostile tree cannot exhaust the vault.
//!
//! No Postgres, no broker state, no protocol types — only descriptors, paths
//! and libc.

use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::{VCS_BROKER_MAX_CONTENT_BYTES, VCS_BROKER_MAX_CONTENT_ENTRIES};

pub(super) fn openat_file(
    parent: RawFd,
    name: &std::ffi::CStr,
    flags: libc::c_int,
) -> Result<std::fs::File, String> {
    // SAFETY: `parent` is a live directory fd and `name` is a direct,
    // NUL-terminated child name. Ownership of the returned fd transfers once.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(format!(
            "VCS broker repository entry open failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

pub(super) fn verify_opened_identity(
    opened: &std::fs::File,
    observed: &libc::stat,
    kind: &str,
) -> Result<(), String> {
    let metadata = opened
        .metadata()
        .map_err(|error| format!("VCS broker repository {kind} identity failed: {error}"))?;
    #[cfg(target_os = "linux")]
    let observed_device = observed.st_dev;
    #[cfg(not(target_os = "linux"))]
    let observed_device = observed.st_dev as u64;
    if metadata.dev() != observed_device || metadata.ino() != observed.st_ino {
        return Err(format!(
            "VCS broker repository {kind} changed before it was opened"
        ));
    }
    Ok(())
}

pub(super) fn readlinkat_path(parent: RawFd, name: &std::ffi::CStr) -> Result<PathBuf, String> {
    let mut buffer = vec![0u8; libc::PATH_MAX as usize + 1];
    // SAFETY: the fd/name identify a symlink and the writable buffer is valid.
    let length = unsafe {
        libc::readlinkat(
            parent,
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if length < 0 {
        return Err(format!(
            "VCS broker repository symlink read failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if length as usize == buffer.len() {
        return Err("VCS broker repository symlink target is too long".to_string());
    }
    buffer.truncate(length as usize);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

pub(super) fn validate_relative_import_symlink(
    relative_path: &Path,
    target: &Path,
) -> Result<(), String> {
    if target.is_absolute() {
        return Err("VCS broker repository symlink escapes its snapshot".to_string());
    }
    let mut resolved = relative_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_os_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for component in target.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(value) => resolved.push(value.to_os_string()),
            std::path::Component::ParentDir => {
                if resolved.pop().is_none() {
                    return Err("VCS broker repository symlink escapes its snapshot".to_string());
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err("VCS broker repository symlink escapes its snapshot".to_string());
            }
        }
    }
    Ok(())
}

struct DirectoryStream(*mut libc::DIR);

impl Drop for DirectoryStream {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { libc::closedir(self.0) };
        }
    }
}

pub(super) fn directory_entry_names(
    directory_fd: RawFd,
) -> Result<Vec<std::ffi::OsString>, String> {
    // Reopen `.` relative to the pinned directory to get an independent file
    // description and directory offset. `dup` would share the retained
    // descriptor's offset and make a second import silently enumerate nothing.
    let dot = b".\0";
    let duplicate = unsafe {
        libc::openat(
            directory_fd,
            dot.as_ptr().cast(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if duplicate < 0 {
        return Err(format!(
            "VCS broker repository directory duplication failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let pointer = unsafe { libc::fdopendir(duplicate) };
    if pointer.is_null() {
        unsafe { libc::close(duplicate) };
        return Err(format!(
            "VCS broker repository directory stream failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let stream = DirectoryStream(pointer);
    let mut names = Vec::new();
    loop {
        set_errno_zero();
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = current_errno();
            if error == 0 {
                break;
            }
            return Err(format!(
                "VCS broker repository directory read failed: {}",
                std::io::Error::from_raw_os_error(error)
            ));
        }
        let bytes = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        names.push(std::ffi::OsString::from_vec(bytes.to_vec()));
    }
    names.sort();
    Ok(names)
}

#[cfg(target_os = "linux")]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd"
))]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

fn set_errno_zero() {
    unsafe { *errno_pointer() = 0 };
}

fn current_errno() -> libc::c_int {
    unsafe { *errno_pointer() }
}

pub(super) fn create_private_broker_directory(
    path: &Path,
    broker_uid: u32,
    broker_gid: u32,
    label: &str,
) -> Result<(), String> {
    std::fs::create_dir(path)
        .map_err(|error| format!("VCS broker {label} cannot be created: {error}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("VCS broker {label} permissions cannot be applied: {error}"))?;
    validate_private_broker_directory(path, broker_uid, broker_gid, label)
}

#[derive(Default)]
pub(super) struct BrokerContentBudget {
    pub(super) entries: usize,
    pub(super) bytes: u64,
}

pub(super) fn copy_broker_content_tree(
    content_root: &Path,
    source: &Path,
    destination: &Path,
    budget: &mut BrokerContentBudget,
) -> Result<(), String> {
    copy_broker_content_tree_with(
        content_root,
        source,
        destination,
        budget,
        &mut |source_path, destination_path| {
            std::fs::copy(source_path, destination_path)
                .map(|_| ())
                .map_err(|error| format!("VCS broker content file copy failed: {error}"))
        },
    )
}

/// Shared validated content-tree traversal. Native CoW backends supply only
/// the regular-file materializer; directory, symlink, budget, mode, sync, and
/// forbidden-metadata handling stay identical to the universal copy path.
pub(super) fn copy_broker_content_tree_with(
    content_root: &Path,
    source: &Path,
    destination: &Path,
    budget: &mut BrokerContentBudget,
    copy_file: &mut dyn FnMut(&Path, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let mut entries = std::fs::read_dir(source)
        .map_err(|error| format!("VCS broker content cannot be enumerated: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("VCS broker content entry is unavailable: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        budget.entries = budget
            .entries
            .checked_add(1)
            .ok_or_else(|| "VCS broker content entry count overflowed".to_string())?;
        if budget.entries > VCS_BROKER_MAX_CONTENT_ENTRIES {
            return Err("VCS broker content exceeds the entry limit".to_string());
        }
        let name = entry.file_name();
        if name == ".git" || name == ".jj" {
            return Err("VCS broker content contains forbidden VCS metadata".to_string());
        }
        let source_path = entry.path();
        let destination_path = destination.join(&name);
        let metadata = std::fs::symlink_metadata(&source_path)
            .map_err(|error| format!("VCS broker content metadata is unavailable: {error}"))?;
        if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&source_path)
                .map_err(|error| format!("VCS broker content symlink is unreadable: {error}"))?;
            validate_contained_content_symlink(content_root, &source_path, &target)?;
            budget.bytes = budget
                .bytes
                .checked_add(target.as_os_str().as_encoded_bytes().len() as u64)
                .ok_or_else(|| "VCS broker content byte count overflowed".to_string())?;
            if budget.bytes > VCS_BROKER_MAX_CONTENT_BYTES {
                return Err("VCS broker content exceeds the byte limit".to_string());
            }
            std::os::unix::fs::symlink(&target, &destination_path)
                .map_err(|error| format!("VCS broker content symlink copy failed: {error}"))?;
        } else if metadata.is_dir() {
            std::fs::create_dir(&destination_path)
                .map_err(|error| format!("VCS broker content directory copy failed: {error}"))?;
            std::fs::set_permissions(&destination_path, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("VCS broker content directory mode failed: {error}"))?;
            copy_broker_content_tree_with(
                content_root,
                &source_path,
                &destination_path,
                budget,
                copy_file,
            )?;
            sync_directory(&destination_path)?;
        } else if metadata.is_file() {
            budget.bytes = budget
                .bytes
                .checked_add(metadata.len())
                .ok_or_else(|| "VCS broker content byte count overflowed".to_string())?;
            if budget.bytes > VCS_BROKER_MAX_CONTENT_BYTES {
                return Err("VCS broker content exceeds the byte limit".to_string());
            }
            copy_file(&source_path, &destination_path)?;
            let mode = if metadata.mode() & 0o111 == 0 {
                0o600
            } else {
                0o700
            };
            std::fs::set_permissions(&destination_path, std::fs::Permissions::from_mode(mode))
                .map_err(|error| format!("VCS broker content file mode failed: {error}"))?;
            std::fs::File::open(&destination_path)
                .and_then(|file| file.sync_all())
                .map_err(|error| format!("VCS broker content file sync failed: {error}"))?;
        } else {
            return Err("VCS broker content contains an unsupported file type".to_string());
        }
    }
    Ok(())
}

fn validate_contained_content_symlink(
    content_root: &Path,
    source_path: &Path,
    target: &Path,
) -> Result<(), String> {
    if target.is_absolute() {
        return Err("VCS broker content symlink escapes the content root".to_string());
    }
    let parent = source_path
        .parent()
        .and_then(|parent| parent.strip_prefix(content_root).ok())
        .ok_or_else(|| {
            "VCS broker content symlink source is outside the content root".to_string()
        })?;
    let mut resolved = parent
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_os_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for component in target.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(value) => {
                if value == ".git" || value == ".jj" {
                    return Err("VCS broker content symlink targets VCS metadata".to_string());
                }
                resolved.push(value.to_os_string());
            }
            std::path::Component::ParentDir => {
                if resolved.pop().is_none() {
                    return Err("VCS broker content symlink escapes the content root".to_string());
                }
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err("VCS broker content symlink escapes the content root".to_string());
            }
        }
    }
    Ok(())
}

pub(super) fn sync_directory(path: &Path) -> Result<(), String> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("VCS broker directory sync failed: {error}"))
}

pub(super) fn validate_private_broker_directory(
    path: &Path,
    broker_uid: u32,
    broker_gid: u32,
    label: &str,
) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("VCS broker {label} metadata is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!(
            "VCS broker {label} must be a non-symlink directory"
        ));
    }
    if metadata.uid() != broker_uid || metadata.gid() != broker_gid {
        return Err(format!(
            "VCS broker {label} must be owned by the dedicated broker identity"
        ));
    }
    if metadata.mode() & 0o7777 != 0o700 {
        return Err(format!("VCS broker {label} must have mode 0700"));
    }
    Ok(())
}
