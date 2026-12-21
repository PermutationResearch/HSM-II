//! Local Rust and Cargo storage inventory for the operator console.
//!
//! This surface only scans known Cargo/Rust locations. Cleanup remains an
//! explicit operator action performed with Cargo after reviewing the command.
//!
//! The scan runs `cargo metadata`, `ps` and four bounded filesystem walks on
//! the host and reports host storage, so it is reserved to the company's
//! human owners/admins and the host platform operator.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    env, fs,
    path::{Path as FsPath, PathBuf},
    process::Command,
};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::super::{canonical_promotion, http_ops, no_db, verify_company};

const SCAN_ENTRY_LIMIT: usize = 250_000;

#[derive(Clone)]
struct SizeScan {
    bytes: u64,
    files: u64,
    directories: u64,
    visited: usize,
    unreadable: u64,
    complete: bool,
    exists: bool,
}

impl SizeScan {
    fn missing() -> Self {
        Self {
            bytes: 0,
            files: 0,
            directories: 0,
            visited: 0,
            unreadable: 0,
            complete: true,
            exists: false,
        }
    }
}

fn allocated_bytes(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks().saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        metadata.len()
    }
}

#[cfg(unix)]
fn file_identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn file_identity(_metadata: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

#[cfg(unix)]
fn device_id(metadata: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.dev())
}

#[cfg(not(unix))]
fn device_id(_metadata: &fs::Metadata) -> Option<u64> {
    None
}

fn scan_size(root: &FsPath) -> SizeScan {
    scan_size_with_limit(root, SCAN_ENTRY_LIMIT)
}

fn scan_size_with_limit(root: &FsPath, entry_limit: usize) -> SizeScan {
    let Ok(root_metadata) = fs::symlink_metadata(root) else {
        return SizeScan::missing();
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return SizeScan::missing();
    }

    let root_device = device_id(&root_metadata);
    let mut pending = vec![root.to_path_buf()];
    let mut seen_files = HashSet::new();
    let mut result = SizeScan {
        bytes: 0,
        files: 0,
        directories: 1,
        visited: 0,
        unreadable: 0,
        complete: true,
        exists: true,
    };

    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                result.unreadable = result.unreadable.saturating_add(1);
                continue;
            }
        };

        for entry in entries {
            let Ok(entry) = entry else {
                result.unreadable = result.unreadable.saturating_add(1);
                continue;
            };
            if result.visited >= entry_limit {
                result.complete = false;
                pending.clear();
                break;
            }
            result.visited += 1;

            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                result.unreadable = result.unreadable.saturating_add(1);
                continue;
            };
            let kind = metadata.file_type();
            if kind.is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if let (Some(expected), Some(actual)) = (root_device, device_id(&metadata)) {
                    if actual != expected {
                        continue;
                    }
                }
                result.directories = result.directories.saturating_add(1);
                pending.push(path);
            } else if metadata.is_file() {
                if file_identity(&metadata).is_some_and(|identity| !seen_files.insert(identity)) {
                    continue;
                }
                result.files = result.files.saturating_add(1);
                result.bytes = result.bytes.saturating_add(allocated_bytes(&metadata));
            }
        }
    }

    result
}

fn configured_path(name: &str, fallback: PathBuf, working_root: &FsPath) -> PathBuf {
    let Some(value) = env::var_os(name) else {
        return fallback;
    };
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        working_root.join(path)
    }
}

fn cargo_metadata(root: &FsPath) -> Option<Value> {
    let manifest = root.join("Cargo.toml");
    if !manifest.is_file() {
        return None;
    }
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn path_hint(path: &FsPath, root: &FsPath, home: Option<&FsPath>) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        if relative.as_os_str().is_empty() {
            return ".".to_owned();
        }
        return format!("./{}", relative.display());
    }
    if let Some(home) = home {
        if let Ok(relative) = path.strip_prefix(home) {
            return format!("~/{}", relative.display());
        }
    }
    "external Rust storage".to_owned()
}

fn nearest_existing(path: &FsPath) -> Option<PathBuf> {
    let mut current = path;
    loop {
        if current.exists() {
            return Some(current.to_path_buf());
        }
        current = current.parent()?;
    }
}

fn available_bytes(path: &FsPath) -> Option<u64> {
    nearest_existing(path).and_then(|existing| fs2::available_space(existing).ok())
}

fn storage_entry(
    id: &str,
    label: &str,
    kind: &str,
    path: &FsPath,
    root: &FsPath,
    home: Option<&FsPath>,
) -> Value {
    storage_value(id, label, kind, path, root, home, scan_size(path))
}

fn storage_value(
    id: &str,
    label: &str,
    kind: &str,
    path: &FsPath,
    root: &FsPath,
    home: Option<&FsPath>,
    scan: SizeScan,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "kind": kind,
        "path_hint": path_hint(path, root, home),
        "exists": scan.exists,
        "bytes": scan.bytes,
        "files": scan.files,
        "directories": scan.directories,
        "visited_entries": scan.visited,
        "unreadable_entries": scan.unreadable,
        "complete": scan.complete,
        // An incomplete scan stopped at the entry limit: its byte and file
        // counts are lower bounds, never totals.
        "entry_limit": SCAN_ENTRY_LIMIT,
        "estimate": if scan.complete { "exact" } else { "lower_bound" },
        "available_bytes": available_bytes(path),
    })
}

/// Why the cleanup suggestion is withheld, if it is.
///
/// A scan that stopped at the entry limit still suggests cleanup: Cargo's own
/// `clean` does not depend on our count, and real debug `target/` trees often
/// exceed the limit. The estimate is then reported as a lower bound. Cleanup
/// is withheld for what does make it unsafe or misleading: no local target,
/// a target outside the workspace, unreadable entries, or an active compiler.
fn cleanup_withheld_reason(
    target: &SizeScan,
    target_is_workspace_local: bool,
    rust_processes: Option<u64>,
) -> Option<String> {
    if !target.exists {
        Some("This workspace has no target directory to clean.".to_owned())
    } else if !target_is_workspace_local {
        Some("Cleanup is limited to a target directory inside this workspace.".to_owned())
    } else if target.unreadable > 0 {
        Some("Some target directory entries could not be read, so cleanup is disabled.".to_owned())
    } else if rust_processes.is_none() {
        Some("The active Rust process check is unavailable on this host.".to_owned())
    } else if rust_processes.unwrap_or_default() > 0 {
        Some("A Cargo or Rust compiler process is active. Wait for it to finish.".to_owned())
    } else {
        None
    }
}

fn running_rust_processes() -> Option<u64> {
    #[cfg(unix)]
    {
        let output = Command::new("ps").args(["-axo", "comm="]).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let count = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| {
                let name = FsPath::new(line.trim())
                    .file_name()
                    .and_then(|part| part.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                matches!(name.as_str(), "cargo" | "rustc" | "rustdoc")
            })
            .count();
        Some(count as u64)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn unavailable_payload(reason: &str) -> Value {
    json!({
        "schema": "hsm.company_os.rust_space.v1",
        "available": false,
        "reason": reason,
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "entries": [],
        "cleanup": {"available": false, "reason": reason},
    })
}

fn inspect_rust_space(root: &FsPath) -> Value {
    let Ok(root) = root.canonicalize() else {
        return unavailable_payload("The current workspace path could not be resolved.");
    };
    let metadata = cargo_metadata(&root);
    let Some(metadata) = metadata else {
        return unavailable_payload("Cargo metadata is unavailable for this workspace.");
    };
    let workspace_matches = metadata
        .get("workspace_root")
        .and_then(Value::as_str)
        .and_then(|workspace| FsPath::new(workspace).canonicalize().ok())
        .is_some_and(|workspace| workspace == root);
    if !workspace_matches {
        return unavailable_payload("Cargo resolved a different workspace root.");
    }
    let Some(target_directory) = metadata
        .get("target_directory")
        .and_then(Value::as_str)
        .map(PathBuf::from)
    else {
        return unavailable_payload("Cargo did not report a target directory.");
    };
    let target_path = if target_directory.is_absolute() {
        target_directory
    } else {
        root.join(target_directory)
    };
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    // Without a home directory there is no default location; an empty
    // fallback would silently scan paths relative to the process directory.
    let missing_home = PathBuf::from("/nonexistent-rust-home");
    let cargo_home = configured_path(
        "CARGO_HOME",
        home.as_ref()
            .map(|path| path.join(".cargo"))
            .unwrap_or_else(|| missing_home.clone()),
        &root,
    );
    let rustup_home = configured_path(
        "RUSTUP_HOME",
        home.as_ref()
            .map(|path| path.join(".rustup"))
            .unwrap_or_else(|| missing_home.clone()),
        &root,
    );
    let target_scan = scan_size(&target_path);
    let mut entries = vec![storage_value(
        "workspace-target",
        "Workspace build output",
        "rebuildable",
        &target_path,
        &root,
        home.as_deref(),
        target_scan.clone(),
    )];
    entries.push(storage_entry(
        "cargo-registry",
        "Cargo registry downloads",
        "offline-cache",
        &cargo_home.join("registry"),
        &root,
        home.as_deref(),
    ));
    entries.push(storage_entry(
        "cargo-git",
        "Cargo Git checkouts",
        "offline-cache",
        &cargo_home.join("git"),
        &root,
        home.as_deref(),
    ));
    entries.push(storage_entry(
        "rustup-toolchains",
        "Rustup toolchains",
        "toolchains",
        &rustup_home.join("toolchains"),
        &root,
        home.as_deref(),
    ));

    let target_canonical = target_path.canonicalize().ok();
    let workspace_target = root.join("target").canonicalize().ok();
    let target_is_workspace_local = target_canonical.is_some()
        && target_canonical == workspace_target
        && fs::symlink_metadata(root.join("target"))
            .map(|metadata| !metadata.file_type().is_symlink())
            .unwrap_or(false);
    let rust_processes = running_rust_processes();
    let clean_reason =
        cleanup_withheld_reason(&target_scan, target_is_workspace_local, rust_processes);

    let cleanup_command = if clean_reason.is_none() && cfg!(unix) {
        Some("CARGO_TARGET_DIR=./target cargo clean --manifest-path Cargo.toml".to_owned())
    } else {
        None
    };
    let workspace_label = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Current workspace");

    json!({
        "schema": "hsm.company_os.rust_space.v1",
        "available": true,
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "workspace": {
            "label": workspace_label,
            "path_hint": path_hint(&root, &root, home.as_deref()),
            "target_directory": path_hint(&target_path, &root, home.as_deref()),
        },
        "entries": entries,
        "running_rust_processes": rust_processes,
        "cleanup": {
            "available": cleanup_command.is_some(),
            "reason": clean_reason,
            "command": cleanup_command,
            "estimated_bytes": target_scan.bytes,
            "estimate": if target_scan.complete { "exact" } else { "lower_bound" },
            "scan_limit_reached": !target_scan.complete,
            "target_directory": path_hint(&target_path, &root, home.as_deref()),
        },
    })
}

async fn get_rust_space(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    http_ops::require_company_human_owner_admin_read(
        pool,
        company_id,
        &headers,
        "the host Rust storage inventory",
    )
    .await?;

    let root = match canonical_promotion::repo_root() {
        Ok(root) => root,
        Err(_) => {
            return Ok(Json(unavailable_payload(
                "The Company OS workspace root could not be resolved.",
            )))
        }
    };
    let report = tokio::task::spawn_blocking(move || inspect_rust_space(&root))
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "rust_space_scan_failed"})),
            )
        })?;
    Ok(Json(report))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/runtime/rust-space",
        get(get_rust_space),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(complete: bool, unreadable: u64) -> SizeScan {
        SizeScan {
            bytes: 10,
            files: 1,
            directories: 1,
            visited: 2,
            unreadable,
            complete,
            exists: true,
        }
    }

    /// A target tree larger than the entry limit used to disable the cleanup
    /// suggestion outright ("scan was incomplete"), so real debug targets
    /// never got one. The limit now only makes the estimate a lower bound.
    #[test]
    fn a_scan_stopped_at_the_entry_limit_still_suggests_cleanup() {
        assert_eq!(
            cleanup_withheld_reason(&scan(false, 0), true, Some(0)),
            None
        );
        assert!(cleanup_withheld_reason(&scan(true, 1), true, Some(0)).is_some());
        assert!(cleanup_withheld_reason(&scan(true, 0), false, Some(0)).is_some());
        assert!(cleanup_withheld_reason(&scan(true, 0), true, Some(1)).is_some());
        assert!(cleanup_withheld_reason(&scan(true, 0), true, None).is_some());
        assert!(cleanup_withheld_reason(&SizeScan::missing(), true, Some(0)).is_some());
    }

    #[test]
    fn the_entry_limit_marks_the_scan_incomplete_and_the_estimate_a_lower_bound() {
        let root = std::env::temp_dir().join(format!("hsm-rust-space-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(root.join("deps")).unwrap();
        for index in 0..5 {
            fs::write(root.join("deps").join(format!("f{index}")), b"x").unwrap();
        }
        let capped = scan_size_with_limit(&root, 3);
        assert!(!capped.complete);
        assert_eq!(capped.visited, 3);
        let full = scan_size_with_limit(&root, 100);
        assert!(full.complete);
        assert_eq!(full.files, 5);
        let entry = storage_value("t", "t", "rebuildable", &root, &root, None, capped);
        assert_eq!(entry["estimate"], "lower_bound");
        assert_eq!(entry["entry_limit"], SCAN_ENTRY_LIMIT);
        let _ = fs::remove_dir_all(&root);
    }
}
