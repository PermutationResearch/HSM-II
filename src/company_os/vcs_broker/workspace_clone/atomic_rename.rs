//! Platform adapters for atomic namespace publication beneath a retained
//! directory descriptor.
//!
//! Callers own containment and identity validation. The names passed here are
//! already-validated direct children of `directory`; this module only performs
//! the kernel-atomic namespace operation. In particular, it never emulates an
//! unavailable primitive with a racy check-then-rename or link/unlink sequence.

use std::ffi::CStr;
use std::fs::File;
use std::os::fd::AsRawFd;

/// Atomically renames `prepared_name` to `final_name` without replacing an
/// existing final child.
pub(super) fn rename_direct_child_exclusive(
    directory: &File,
    prepared_name: &CStr,
    final_name: &CStr,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let result = unsafe {
            libc::renameatx_np(
                directory.as_raw_fd(),
                prepared_name.as_ptr(),
                directory.as_raw_fd(),
                final_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        return rename_result(
            libc::c_long::from(result),
            "exclusive atomic rename",
            AtomicRenameKind::Exclusive,
        );
    }

    #[cfg(target_os = "linux")]
    {
        const RENAME_NOREPLACE: libc::c_uint = 1;
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                directory.as_raw_fd(),
                prepared_name.as_ptr(),
                directory.as_raw_fd(),
                final_name.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        return rename_result(
            result,
            "exclusive atomic rename",
            AtomicRenameKind::Exclusive,
        );
    }

    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    {
        Err(format!(
            "VCS broker exclusive atomic rename unsupported on {}: no native no-replace rename primitive",
            std::env::consts::OS
        ))
    }

    #[cfg(not(unix))]
    {
        Err(format!(
            "VCS broker exclusive atomic rename unsupported on {}: no native no-replace rename primitive",
            std::env::consts::OS
        ))
    }
}

/// Atomically exchanges two existing direct children of `directory`.
pub(super) fn exchange_direct_children(
    directory: &File,
    first_name: &CStr,
    second_name: &CStr,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let result = unsafe {
            libc::renameatx_np(
                directory.as_raw_fd(),
                first_name.as_ptr(),
                directory.as_raw_fd(),
                second_name.as_ptr(),
                libc::RENAME_SWAP,
            )
        };
        return rename_result(
            libc::c_long::from(result),
            "atomic child exchange",
            AtomicRenameKind::Exchange,
        );
    }

    #[cfg(target_os = "linux")]
    {
        const RENAME_EXCHANGE: libc::c_uint = 2;
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                directory.as_raw_fd(),
                first_name.as_ptr(),
                directory.as_raw_fd(),
                second_name.as_ptr(),
                RENAME_EXCHANGE,
            )
        };
        return rename_result(result, "atomic child exchange", AtomicRenameKind::Exchange);
    }

    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    {
        Err(format!(
            "VCS broker atomic child exchange unsupported on {}: no native exchange rename primitive",
            std::env::consts::OS
        ))
    }

    #[cfg(not(unix))]
    {
        Err(format!(
            "VCS broker atomic child exchange unsupported on {}: no native exchange rename primitive",
            std::env::consts::OS
        ))
    }
}

#[derive(Clone, Copy)]
enum AtomicRenameKind {
    Exclusive,
    Exchange,
}

fn rename_result(
    result: libc::c_long,
    operation: &'static str,
    kind: AtomicRenameKind,
) -> Result<(), String> {
    if result == 0 {
        return Ok(());
    }

    let error = std::io::Error::last_os_error();
    let raw_errno = error.raw_os_error();
    let classification = match raw_errno {
        Some(errno) if errno_is_unsupported(errno) => "unsupported",
        Some(errno) if errno_is_conflict(errno, kind) => "conflict",
        _ => "failed",
    };
    let raw_errno = raw_errno
        .map(|errno| format!("raw errno {errno}"))
        .unwrap_or_else(|| "raw errno unavailable".to_string());
    Err(format!(
        "VCS broker {operation} {classification} ({raw_errno}): {error}"
    ))
}

fn errno_is_unsupported(errno: libc::c_int) -> bool {
    errno == libc::ENOSYS
        || errno == libc::EINVAL
        || errno == libc::EOPNOTSUPP
        || errno == libc::ENOTSUP
}

fn errno_is_conflict(errno: libc::c_int, kind: AtomicRenameKind) -> bool {
    match kind {
        AtomicRenameKind::Exclusive => errno == libc::EEXIST || errno == libc::ENOTEMPTY,
        AtomicRenameKind::Exchange => false,
    }
}
