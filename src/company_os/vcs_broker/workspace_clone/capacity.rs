//! Low-water admission checks for governed workspace clone staging.
//!
//! Native CoW makes the initial clone cheap, but later private writes can still
//! fail with `ENOSPC`. This policy deliberately does not pretend to reserve the
//! clone's unknown future divergence. It preserves a configurable emergency
//! floor before and after staging so already-constrained filesystems fail before
//! a workspace is published.

use std::os::fd::AsRawFd;

pub(super) const WORKSPACE_CLONE_CAPACITY_POLICY: &str = "workspace_clone_free_space.v1";
pub(super) const WORKSPACE_CLONE_MIN_FREE_BYTES_ENV: &str = "HSM_VCS_CLONE_MIN_FREE_BYTES";
pub(super) const DEFAULT_WORKSPACE_CLONE_MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkspaceCloneCapacityPhase {
    BeforeMaterialization,
    BeforePublication,
}

impl WorkspaceCloneCapacityPhase {
    fn slug(self) -> &'static str {
        match self {
            Self::BeforeMaterialization => "before_materialization",
            Self::BeforePublication => "before_publication",
        }
    }
}

pub(super) fn configured_workspace_clone_min_free_bytes() -> Result<u64, String> {
    match std::env::var(WORKSPACE_CLONE_MIN_FREE_BYTES_ENV) {
        Ok(raw) => raw.parse::<u64>().map_err(|error| {
            format!(
                "VCS broker workspace clone capacity policy {WORKSPACE_CLONE_CAPACITY_POLICY} has invalid {WORKSPACE_CLONE_MIN_FREE_BYTES_ENV}={raw:?}: {error}"
            )
        }),
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_WORKSPACE_CLONE_MIN_FREE_BYTES),
        Err(error) => Err(format!(
            "VCS broker workspace clone capacity policy {WORKSPACE_CLONE_CAPACITY_POLICY} cannot read {WORKSPACE_CLONE_MIN_FREE_BYTES_ENV}: {error}"
        )),
    }
}

pub(super) fn enforce_workspace_clone_capacity(
    publication_directory: &std::fs::File,
    floor_bytes: u64,
    phase: WorkspaceCloneCapacityPhase,
) -> Result<u64, String> {
    let available_bytes = available_bytes(publication_directory)?;
    ensure_workspace_clone_capacity(available_bytes, floor_bytes, phase)?;
    Ok(available_bytes)
}

fn available_bytes(publication_directory: &std::fs::File) -> Result<u64, String> {
    let mut statistics = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let result =
        unsafe { libc::fstatvfs(publication_directory.as_raw_fd(), statistics.as_mut_ptr()) };
    if result != 0 {
        return Err(format!(
            "VCS broker workspace clone capacity probe failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let statistics = unsafe { statistics.assume_init() };
    let fragment_size = if statistics.f_frsize == 0 {
        statistics.f_bsize
    } else {
        statistics.f_frsize
    };
    available_block_bytes(statistics.f_bavail, fragment_size)
}

// The widths of statvfs block counters and sizes depend on the host ABI.
fn available_block_bytes(
    blocks: impl Into<u64>,
    block_size: impl Into<u64>,
) -> Result<u64, String> {
    blocks
        .into()
        .checked_mul(block_size.into())
        .ok_or_else(|| "VCS broker workspace clone available-byte count overflowed".to_string())
}

pub(super) fn ensure_workspace_clone_capacity(
    available_bytes: u64,
    floor_bytes: u64,
    phase: WorkspaceCloneCapacityPhase,
) -> Result<(), String> {
    if available_bytes < floor_bytes {
        return Err(format!(
            "workspace_clone_insufficient_space: policy={WORKSPACE_CLONE_CAPACITY_POLICY} phase={} available_bytes={available_bytes} floor_bytes={floor_bytes}",
            phase.slug()
        ));
    }
    Ok(())
}
