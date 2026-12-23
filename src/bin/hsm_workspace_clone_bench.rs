//! Deterministic, threshold-free benchmark for Company OS workspace cloning.
//!
//! The fixture approximates an agent checkout: many small source/config files,
//! medium artifacts, an executable, a nested directory graph, and a contained
//! symlink. Each run mutates roughly one percent of regular files and verifies
//! that the source tree remains unchanged. Results are JSON so repeated runs on
//! APFS, Btrfs, XFS, ext4, and fallback filesystems can be compared externally
//! without turning one machine's timing into a correctness gate.

use std::io::{Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyper_stigmergy::company_os::vcs_broker::VcsBrokerVault;
use serde::Serialize;

const SMALL_FILE_COUNT: usize = 2_000;
const SMALL_FILE_BYTES: usize = 4 * 1024;
const MEDIUM_FILE_COUNT: usize = 32;
const MEDIUM_FILE_BYTES: usize = 1024 * 1024;

#[derive(Serialize)]
struct BenchmarkReport {
    schema: &'static str,
    platform: &'static str,
    workload: WorkloadReport,
    runs: Vec<CloneRunReport>,
}

#[derive(Serialize)]
struct WorkloadReport {
    small_file_count: usize,
    small_file_bytes: usize,
    medium_file_count: usize,
    medium_file_bytes: usize,
    regular_file_count: usize,
    logical_bytes: u64,
    mutation_target_percent: u8,
}

#[derive(Serialize)]
struct CloneRunReport {
    mode: &'static str,
    backend: &'static str,
    copy_on_write: bool,
    clone_latency_ms: f64,
    mutation_latency_ms: f64,
    cleanup_latency_ms: f64,
    mutated_file_count: usize,
    isolation_verified: bool,
    free_bytes_before_clone: u64,
    free_bytes_after_clone: u64,
    free_bytes_after_mutation: u64,
    free_bytes_after_cleanup: u64,
    clone_allocated_delta_bytes: i128,
    mutation_allocated_delta_bytes: i128,
    cleanup_recovered_delta_bytes: i128,
}

fn main() -> Result<(), String> {
    let temporary = tempfile::tempdir()
        .map_err(|error| format!("workspace clone benchmark tempdir failed: {error}"))?;
    set_mode(temporary.path(), 0o700)?;
    for child in [
        "repositories",
        "staging",
        "published",
        "rewinds",
        "executables",
    ] {
        create_private_directory(&temporary.path().join(child))?;
    }
    let identity = std::fs::metadata(temporary.path())
        .map_err(|error| format!("workspace clone benchmark identity failed: {error}"))?;
    let vault = VcsBrokerVault::open(temporary.path(), identity.uid(), identity.gid())?;
    let source_slug = format!("workspace-{}", "1".repeat(32));
    let source = vault.published_root().join(&source_slug);
    let regular_files = seed_agent_workload(&source)?;
    let logical_bytes = regular_files.iter().try_fold(0_u64, |total, path| {
        let length = std::fs::metadata(path)
            .map_err(|error| format!("workspace clone benchmark stat failed: {error}"))?
            .len();
        total
            .checked_add(length)
            .ok_or_else(|| "workspace clone benchmark byte count overflowed".to_string())
    })?;

    let native = run_clone(
        &vault,
        &source_slug,
        &format!("workspace-{}", "2".repeat(32)),
        &source,
        &regular_files,
        "native_auto",
        false,
    )?;
    let fallback = run_clone(
        &vault,
        &source_slug,
        &format!("workspace-{}", "3".repeat(32)),
        &source,
        &regular_files,
        "forced_recursive",
        true,
    )?;
    let report = BenchmarkReport {
        schema: "company_os.workspace_clone_benchmark.v1",
        platform: std::env::consts::OS,
        workload: WorkloadReport {
            small_file_count: SMALL_FILE_COUNT,
            small_file_bytes: SMALL_FILE_BYTES,
            medium_file_count: MEDIUM_FILE_COUNT,
            medium_file_bytes: MEDIUM_FILE_BYTES,
            regular_file_count: regular_files.len(),
            logical_bytes,
            mutation_target_percent: 1,
        },
        runs: vec![native, fallback],
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&report)
            .map_err(|error| format!("workspace clone benchmark JSON failed: {error}"))?
    );
    Ok(())
}

fn run_clone(
    vault: &VcsBrokerVault,
    source_slug: &str,
    clone_slug: &str,
    source: &Path,
    regular_files: &[PathBuf],
    mode: &'static str,
    force_fallback: bool,
) -> Result<CloneRunReport, String> {
    let destination = vault.published_root().join(clone_slug);
    let free_bytes_before_clone = available_bytes(vault.published_root())?;
    let clone_started = Instant::now();
    let receipt = vault.clone_published_workspace(source_slug, clone_slug, force_fallback)?;
    let clone_latency = clone_started.elapsed();
    let free_bytes_after_clone = available_bytes(vault.published_root())?;

    let mutation_started = Instant::now();
    let mutated_file_count = mutate_one_percent(source, &destination, regular_files)?;
    let mutation_latency = mutation_started.elapsed();
    let free_bytes_after_mutation = available_bytes(vault.published_root())?;
    let isolation_verified = verify_isolation(source, &destination, regular_files)?;

    let cleanup_started = Instant::now();
    vault.remove_published_workspace(clone_slug)?;
    let cleanup_latency = cleanup_started.elapsed();
    let free_bytes_after_cleanup = available_bytes(vault.published_root())?;

    Ok(CloneRunReport {
        mode,
        backend: receipt.backend().slug(),
        copy_on_write: receipt.backend().is_copy_on_write(),
        clone_latency_ms: milliseconds(clone_latency),
        mutation_latency_ms: milliseconds(mutation_latency),
        cleanup_latency_ms: milliseconds(cleanup_latency),
        mutated_file_count,
        isolation_verified,
        free_bytes_before_clone,
        free_bytes_after_clone,
        free_bytes_after_mutation,
        free_bytes_after_cleanup,
        clone_allocated_delta_bytes: signed_delta(free_bytes_after_clone, free_bytes_before_clone),
        mutation_allocated_delta_bytes: signed_delta(
            free_bytes_after_mutation,
            free_bytes_after_clone,
        ),
        cleanup_recovered_delta_bytes: signed_growth(
            free_bytes_after_cleanup,
            free_bytes_after_mutation,
        ),
    })
}

fn seed_agent_workload(source: &Path) -> Result<Vec<PathBuf>, String> {
    create_private_directory(source)?;
    let small = source.join("packages").join("agent").join("src");
    let medium = source.join("artifacts").join("index");
    let scripts = source.join("scripts");
    let links = source.join("links");
    for directory in [&small, &medium, &scripts, &links] {
        create_private_directory_chain(directory, source)?;
    }

    let mut files = Vec::with_capacity(SMALL_FILE_COUNT + MEDIUM_FILE_COUNT + 1);
    for index in 0..SMALL_FILE_COUNT {
        let path = small.join(format!("unit-{index:05}.rs"));
        write_deterministic_file(&path, SMALL_FILE_BYTES, index as u64)?;
        files.push(path);
    }
    for index in 0..MEDIUM_FILE_COUNT {
        let path = medium.join(format!("shard-{index:03}.bin"));
        write_deterministic_file(&path, MEDIUM_FILE_BYTES, 10_000 + index as u64)?;
        files.push(path);
    }
    let executable = scripts.join("agent-check");
    std::fs::write(&executable, b"#!/bin/sh\nexit 0\n")
        .map_err(|error| format!("workspace clone benchmark executable write failed: {error}"))?;
    set_mode(&executable, 0o700)?;
    files.push(executable);
    std::os::unix::fs::symlink(
        "../packages/agent/src/unit-00000.rs",
        links.join("entrypoint"),
    )
    .map_err(|error| format!("workspace clone benchmark symlink failed: {error}"))?;
    sync_directory(source)?;
    Ok(files)
}

fn create_private_directory_chain(path: &Path, root: &Path) -> Result<(), String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "workspace clone benchmark directory escaped its root".to_string())?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        if !current.exists() {
            create_private_directory(&current)?;
        }
    }
    Ok(())
}

fn create_private_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir(path)
        .map_err(|error| format!("workspace clone benchmark mkdir failed: {error}"))?;
    set_mode(path, 0o700)
}

fn write_deterministic_file(path: &Path, bytes: usize, seed: u64) -> Result<(), String> {
    let mut file = std::fs::File::create(path)
        .map_err(|error| format!("workspace clone benchmark file create failed: {error}"))?;
    let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
    let mut block = [0_u8; 4096];
    let mut remaining = bytes;
    while remaining != 0 {
        for byte in &mut block {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
        let length = remaining.min(block.len());
        file.write_all(&block[..length])
            .map_err(|error| format!("workspace clone benchmark file write failed: {error}"))?;
        remaining -= length;
    }
    file.sync_all()
        .map_err(|error| format!("workspace clone benchmark file sync failed: {error}"))?;
    set_mode(path, 0o600)
}

fn mutate_one_percent(
    source: &Path,
    destination: &Path,
    regular_files: &[PathBuf],
) -> Result<usize, String> {
    let mutation_count = regular_files.len().div_ceil(100).max(1);
    for source_path in regular_files.iter().take(mutation_count) {
        let relative = source_path
            .strip_prefix(source)
            .map_err(|_| "workspace clone benchmark mutation path escaped source".to_string())?;
        let clone_path = destination.join(relative);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&clone_path)
            .map_err(|error| format!("workspace clone benchmark mutation open failed: {error}"))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|error| format!("workspace clone benchmark mutation seek failed: {error}"))?;
        file.write_all(b"COW-DIVERGENCE")
            .map_err(|error| format!("workspace clone benchmark mutation write failed: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("workspace clone benchmark mutation sync failed: {error}"))?;
    }
    std::fs::write(destination.join("agent-created.txt"), b"clone-only\n")
        .map_err(|error| format!("workspace clone benchmark new file failed: {error}"))?;
    Ok(mutation_count)
}

fn verify_isolation(
    source: &Path,
    destination: &Path,
    regular_files: &[PathBuf],
) -> Result<bool, String> {
    let mutation_count = regular_files.len().div_ceil(100).max(1);
    for source_path in regular_files.iter().take(mutation_count) {
        let relative = source_path.strip_prefix(source).map_err(|_| {
            "workspace clone benchmark verification path escaped source".to_string()
        })?;
        let source_prefix = read_prefix(source_path, 14)?;
        let clone_prefix = read_prefix(&destination.join(relative), 14)?;
        if clone_prefix != b"COW-DIVERGENCE" || source_prefix == clone_prefix {
            return Ok(false);
        }
    }
    Ok(!source.join("agent-created.txt").exists())
}

fn read_prefix(path: &Path, length: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("workspace clone benchmark verification open failed: {error}"))?;
    let mut bytes = vec![0_u8; length];
    file.read_exact(&mut bytes)
        .map_err(|error| format!("workspace clone benchmark verification read failed: {error}"))?;
    Ok(bytes)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("workspace clone benchmark chmod failed: {error}"))
}

fn sync_directory(path: &Path) -> Result<(), String> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("workspace clone benchmark directory sync failed: {error}"))
}

fn available_bytes(path: &Path) -> Result<u64, String> {
    let file = std::fs::File::open(path)
        .map_err(|error| format!("workspace clone benchmark capacity open failed: {error}"))?;
    let mut statistics = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let result = unsafe { libc::fstatvfs(file.as_raw_fd(), statistics.as_mut_ptr()) };
    if result != 0 {
        return Err(format!(
            "workspace clone benchmark capacity probe failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let statistics = unsafe { statistics.assume_init() };
    let fragment_size = if statistics.f_frsize == 0 {
        statistics.f_bsize
    } else {
        statistics.f_frsize
    };
    // statvfs field widths vary between Darwin and Linux.
    u64::try_from(u128::from(statistics.f_bavail) * u128::from(fragment_size))
        .map_err(|_| "workspace clone benchmark available-byte count overflowed".to_string())
}

fn signed_delta(after: u64, before: u64) -> i128 {
    i128::from(before) - i128::from(after)
}

fn signed_growth(after: u64, before: u64) -> i128 {
    i128::from(after) - i128::from(before)
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}
