//! Copy-on-Write workspace provisioning primitive (bead
//! `hsm-cow-workspace-isolation-y5x`, first slice).
//!
//! Gives a subagent an isolated writable snapshot of a source tree in
//! O(metadata) time where the filesystem supports it, so parallel subagents
//! cannot collide on files even outside lease-covered paths. This module is
//! the **probe-and-degrade provisioning core** only: it selects a clone
//! strategy by capability (never by assumption), provisions the clone with
//! strict path containment, and reports which strategy actually ran so the
//! caller can receipt it.
//!
//! It deliberately does NOT own the workspace ledger, receipts, or broker
//! reconciliation — those compose above this primitive in a later slice. CoW
//! addresses write collision, not merge: reconciling a divergent clone goes
//! back through the broker.
//!
//! ## Strategy order (documented, forced-fallback testable)
//!
//! 1. `AppleClonefile` — APFS `clonefile(2)`, a whole-tree metadata clone
//!    (macOS). Fails cross-device with `EXDEV`, which degrades explicitly.
//! 2. `LinuxReflink` — `FICLONE` reflink per file (ext4/XFS/BTRFS). *Not
//!    implemented in this slice*; the enum variant and probe seam exist so the
//!    Linux path lands without reshaping callers.
//! 3. `RecursiveCopy` — the universal fallback: a plain recursive byte copy.
//!    Always available.
//!
//! The strategy is chosen by an attempted clone, not by sniffing the
//! filesystem type: an `EXDEV`/`ENOTSUP`/`EOPNOTSUPP` from the CoW syscall
//! degrades to the next strategy and is reported, never silently assumed.

use std::path::{Path, PathBuf};

/// Which provisioning strategy produced a clone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CowStrategy {
    /// APFS `clonefile(2)` whole-tree clone.
    AppleClonefile,
    /// Linux `FICLONE` reflink (not yet implemented in this slice).
    LinuxReflink,
    /// Plain recursive byte copy (universal fallback).
    RecursiveCopy,
}

impl CowStrategy {
    /// A stable label for receipts and ledger evidence.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::AppleClonefile => "apple_clonefile",
            Self::LinuxReflink => "linux_reflink",
            Self::RecursiveCopy => "recursive_copy",
        }
    }

    /// Whether this strategy is a true copy-on-write clone (vs a full copy).
    #[must_use]
    pub fn is_copy_on_write(self) -> bool {
        matches!(self, Self::AppleClonefile | Self::LinuxReflink)
    }
}

/// Why a CoW strategy degraded to the next one — receipted, never silent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CowDegradation {
    /// The clone would cross a filesystem boundary (`EXDEV`).
    CrossDevice { strategy: CowStrategy },
    /// The filesystem does not support the CoW operation
    /// (`ENOTSUP`/`EOPNOTSUPP`).
    Unsupported { strategy: CowStrategy },
    /// The platform has no CoW strategy compiled in.
    NoCowStrategy,
}

impl CowDegradation {
    #[must_use]
    pub fn reason(&self) -> &'static str {
        match self {
            Self::CrossDevice { .. } => "cross_device",
            Self::Unsupported { .. } => "unsupported",
            Self::NoCowStrategy => "no_cow_strategy",
        }
    }
}

/// The outcome of provisioning: the destination, the strategy that produced
/// it, and any degradations that were tried and receipted before it.
#[derive(Clone, Debug)]
pub struct CowProvisionOutcome {
    pub destination: PathBuf,
    pub strategy: CowStrategy,
    /// Degradations observed before the successful strategy, in order — each
    /// is a receiptable fact ("clonefile refused cross-device, fell back").
    pub degradations: Vec<CowDegradation>,
}

/// Forces a specific provisioning posture, for tests and for operators who
/// must pin the fallback (e.g. audited environments that forbid CoW).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CowForce {
    /// Probe from the top of the strategy order (normal operation).
    #[default]
    Auto,
    /// Skip all CoW strategies and use the recursive-copy fallback. The
    /// forced-fallback path the acceptance criteria require to be testable.
    RecursiveCopyOnly,
}

/// Every way provisioning can fail outright (as opposed to degrading).
#[derive(Debug)]
pub enum CowError {
    SourceNotDirectory(PathBuf),
    DestinationExists(PathBuf),
    OutsideGovernedRoot {
        destination: PathBuf,
        root: PathBuf,
    },
    SourceOutsideGovernedRoot {
        source: PathBuf,
        root: PathBuf,
    },
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for CowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceNotDirectory(path) => {
                write!(
                    f,
                    "CoW source does not exist or is not a directory: {}",
                    path.display()
                )
            }
            Self::DestinationExists(path) => {
                write!(f, "CoW destination already exists: {}", path.display())
            }
            Self::OutsideGovernedRoot { destination, root } => write!(
                f,
                "CoW destination {} is not contained under the governed root {}",
                destination.display(),
                root.display()
            ),
            Self::SourceOutsideGovernedRoot { source, root } => write!(
                f,
                "CoW source {} is not contained under the governed root {}",
                source.display(),
                root.display()
            ),
            Self::Io { path, source } => {
                write!(
                    f,
                    "CoW provisioning I/O failed at {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for CowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Provisions an isolated writable clone of `source` at `destination`, both of
/// which must be contained under `governed_root`. Selects a strategy by
/// capability with explicit, receipted degradation, and never lets a clone
/// escape the governed root or follow a symlink out of it.
///
/// # Errors
///
/// [`CowError`] for containment violations, a pre-existing destination, a
/// missing source, or an I/O failure that no fallback can recover.
pub fn provision_clone(
    governed_root: &Path,
    source: &Path,
    destination: &Path,
    force: CowForce,
) -> Result<CowProvisionOutcome, CowError> {
    let root = canonical_existing(governed_root)?;
    // The source must exist and be a directory; canonicalize it (resolving
    // symlinks) and prove the resolved path is inside the governed root.
    let source_real = source.canonicalize().map_err(|error| CowError::Io {
        path: source.to_owned(),
        source: error,
    })?;
    if !source_real.is_dir() {
        return Err(CowError::SourceNotDirectory(source.to_owned()));
    }
    if !is_contained(&root, &source_real) {
        return Err(CowError::SourceOutsideGovernedRoot {
            source: source_real,
            root,
        });
    }
    // The destination must NOT yet exist; its parent must resolve inside the
    // governed root so a symlinked parent cannot redirect the clone out.
    if destination.exists() {
        return Err(CowError::DestinationExists(destination.to_owned()));
    }
    let parent = destination.parent().ok_or_else(|| CowError::Io {
        path: destination.to_owned(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        ),
    })?;
    let parent_real = canonical_existing(parent)?;
    if !is_contained(&root, &parent_real) {
        return Err(CowError::OutsideGovernedRoot {
            destination: destination.to_owned(),
            root,
        });
    }
    let final_destination =
        parent_real.join(destination.file_name().ok_or_else(|| CowError::Io {
            path: destination.to_owned(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination has no name",
            ),
        })?);

    let mut degradations = Vec::new();
    let strategies = strategy_order(force);
    for strategy in strategies {
        match attempt_strategy(strategy, &source_real, &final_destination) {
            Ok(()) => {
                return Ok(CowProvisionOutcome {
                    destination: final_destination,
                    strategy,
                    degradations,
                });
            }
            Err(StrategyOutcome::Degrade(degradation)) => {
                degradations.push(degradation);
            }
            Err(StrategyOutcome::Fatal(error)) => {
                // A partial clone must never be left behind under the root.
                let _ = std::fs::remove_dir_all(&final_destination);
                return Err(error);
            }
        }
    }
    // strategy_order always ends in RecursiveCopy, which never degrades, so
    // this is unreachable in practice; keep it explicit rather than panic.
    Err(CowError::Io {
        path: final_destination,
        source: std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no CoW strategy succeeded and the fallback was unavailable",
        ),
    })
}

enum StrategyOutcome {
    Degrade(CowDegradation),
    Fatal(CowError),
}

// Not `vec![..]`, which clippy suggests: the first element is
// `#[cfg(target_os = "macos")]`, and a cfg attribute cannot gate one element of
// a `vec!` literal. The pushes have to stay statements. The allow sits on the
// function because the lint spans the whole statement sequence, not the `let`.
#[allow(clippy::vec_init_then_push)]
fn strategy_order(force: CowForce) -> Vec<CowStrategy> {
    match force {
        CowForce::RecursiveCopyOnly => vec![CowStrategy::RecursiveCopy],
        CowForce::Auto => {
            let mut order = Vec::new();
            #[cfg(target_os = "macos")]
            order.push(CowStrategy::AppleClonefile);
            // LinuxReflink lands in a later slice; RecursiveCopy is universal.
            order.push(CowStrategy::RecursiveCopy);
            order
        }
    }
}

fn attempt_strategy(
    strategy: CowStrategy,
    source: &Path,
    destination: &Path,
) -> Result<(), StrategyOutcome> {
    match strategy {
        CowStrategy::AppleClonefile => apple_clonefile(source, destination),
        CowStrategy::LinuxReflink => Err(StrategyOutcome::Degrade(CowDegradation::Unsupported {
            strategy: CowStrategy::LinuxReflink,
        })),
        CowStrategy::RecursiveCopy => {
            recursive_copy(source, destination).map_err(StrategyOutcome::Fatal)
        }
    }
}

#[cfg(target_os = "macos")]
fn apple_clonefile(source: &Path, destination: &Path) -> Result<(), StrategyOutcome> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let src = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        StrategyOutcome::Fatal(CowError::Io {
            path: source.to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "source path has a NUL"),
        })
    })?;
    let dst = CString::new(destination.as_os_str().as_bytes()).map_err(|_| {
        StrategyOutcome::Fatal(CowError::Io {
            path: destination.to_owned(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination path has a NUL",
            ),
        })
    })?;
    // SAFETY: both pointers are valid NUL-terminated C strings for the call;
    // clonefile does not retain them.
    let rc = unsafe { libc::clonefile(src.as_ptr(), dst.as_ptr(), 0) };
    if rc == 0 {
        return Ok(());
    }
    let errno = std::io::Error::last_os_error();
    match errno.raw_os_error() {
        // Cross-device or unsupported filesystem: degrade explicitly.
        Some(libc::EXDEV) => Err(StrategyOutcome::Degrade(CowDegradation::CrossDevice {
            strategy: CowStrategy::AppleClonefile,
        })),
        Some(libc::ENOTSUP) | Some(libc::EOPNOTSUPP) => {
            Err(StrategyOutcome::Degrade(CowDegradation::Unsupported {
                strategy: CowStrategy::AppleClonefile,
            }))
        }
        _ => Err(StrategyOutcome::Fatal(CowError::Io {
            path: destination.to_owned(),
            source: errno,
        })),
    }
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::unnecessary_wraps)]
fn apple_clonefile(_source: &Path, _destination: &Path) -> Result<(), StrategyOutcome> {
    Err(StrategyOutcome::Degrade(CowDegradation::Unsupported {
        strategy: CowStrategy::AppleClonefile,
    }))
}

/// Recursive byte copy that refuses to follow a symlink out of the tree: a
/// symlink is copied AS a symlink (not dereferenced), so it cannot smuggle a
/// write target outside the clone.
fn recursive_copy(source: &Path, destination: &Path) -> Result<(), CowError> {
    std::fs::create_dir(destination).map_err(|error| CowError::Io {
        path: destination.to_owned(),
        source: error,
    })?;
    for entry in std::fs::read_dir(source).map_err(|error| CowError::Io {
        path: source.to_owned(),
        source: error,
    })? {
        let entry = entry.map_err(|error| CowError::Io {
            path: source.to_owned(),
            source: error,
        })?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let file_type = entry.file_type().map_err(|error| CowError::Io {
            path: from.clone(),
            source: error,
        })?;
        if file_type.is_symlink() {
            let target = std::fs::read_link(&from).map_err(|error| CowError::Io {
                path: from.clone(),
                source: error,
            })?;
            std::os::unix::fs::symlink(&target, &to).map_err(|error| CowError::Io {
                path: to.clone(),
                source: error,
            })?;
        } else if file_type.is_dir() {
            recursive_copy(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|error| CowError::Io {
                path: to.clone(),
                source: error,
            })?;
        }
    }
    Ok(())
}

fn canonical_existing(path: &Path) -> Result<PathBuf, CowError> {
    path.canonicalize().map_err(|error| CowError::Io {
        path: path.to_owned(),
        source: error,
    })
}

/// Whether `candidate` (already canonicalized) is `root` or a descendant of it.
fn is_contained(root: &Path, candidate: &Path) -> bool {
    candidate == root || candidate.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn seed_source(root: &Path, name: &str) -> PathBuf {
        let source = root.join(name);
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.txt"), b"alpha").unwrap();
        fs::create_dir(source.join("nested")).unwrap();
        fs::write(source.join("nested/b.txt"), b"beta").unwrap();
        source
    }

    #[test]
    fn provisions_an_isolated_writable_clone_and_reports_its_strategy() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let source = seed_source(&root, "src");
        let outcome = provision_clone(&root, &source, &root.join("clone"), CowForce::Auto).unwrap();

        // The clone is a faithful, independent copy.
        assert_eq!(
            fs::read(outcome.destination.join("a.txt")).unwrap(),
            b"alpha"
        );
        assert_eq!(
            fs::read(outcome.destination.join("nested/b.txt")).unwrap(),
            b"beta"
        );
        // Writing into the clone does not touch the source (isolation).
        fs::write(outcome.destination.join("a.txt"), b"changed").unwrap();
        assert_eq!(fs::read(source.join("a.txt")).unwrap(), b"alpha");

        // On macOS the first strategy is the real CoW clone; elsewhere the
        // universal fallback. Either way the strategy is reported, never
        // assumed.
        if cfg!(target_os = "macos") {
            assert_eq!(outcome.strategy, CowStrategy::AppleClonefile);
            assert!(outcome.strategy.is_copy_on_write());
        } else {
            assert_eq!(outcome.strategy, CowStrategy::RecursiveCopy);
        }
    }

    #[test]
    fn forced_fallback_uses_recursive_copy_and_is_faithful() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let source = seed_source(&root, "src");
        let outcome = provision_clone(
            &root,
            &source,
            &root.join("copy-clone"),
            CowForce::RecursiveCopyOnly,
        )
        .unwrap();
        assert_eq!(outcome.strategy, CowStrategy::RecursiveCopy);
        assert!(!outcome.strategy.is_copy_on_write());
        assert_eq!(
            fs::read(outcome.destination.join("nested/b.txt")).unwrap(),
            b"beta"
        );
    }

    #[test]
    fn a_symlink_is_cloned_as_a_symlink_not_dereferenced_out_of_the_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        // A secret OUTSIDE the governed root the clone must not absorb.
        let outside = tmp
            .path()
            .parent()
            .unwrap()
            .join(format!("cow-secret-{}", std::process::id()));
        fs::write(&outside, b"TOP SECRET").unwrap();
        let source = seed_source(&root, "src");
        std::os::unix::fs::symlink(&outside, source.join("link")).unwrap();

        let outcome = provision_clone(
            &root,
            &source,
            &root.join("clone"),
            CowForce::RecursiveCopyOnly,
        )
        .unwrap();
        let link = outcome.destination.join("link");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the entry must remain a symlink, not a materialized copy of the secret"
        );
        fs::remove_file(&outside).ok();
    }

    #[test]
    fn a_destination_outside_the_governed_root_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("governed");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let source = seed_source(&root, "src");
        // A destination whose parent is OUTSIDE the governed root.
        let escaped = tmp.path().join("escape");
        let error = provision_clone(&root, &source, &escaped, CowForce::Auto).unwrap_err();
        assert!(matches!(error, CowError::OutsideGovernedRoot { .. }));
    }

    #[test]
    fn a_source_outside_the_governed_root_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("governed");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let outside_source = seed_source(tmp.path(), "outside-src");
        let error = provision_clone(&root, &outside_source, &root.join("clone"), CowForce::Auto)
            .unwrap_err();
        assert!(matches!(error, CowError::SourceOutsideGovernedRoot { .. }));
    }

    #[test]
    fn a_pre_existing_destination_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let source = seed_source(&root, "src");
        let dest = root.join("clone");
        fs::create_dir(&dest).unwrap();
        let error = provision_clone(&root, &source, &dest, CowForce::Auto).unwrap_err();
        assert!(matches!(error, CowError::DestinationExists(_)));
    }

    #[test]
    fn strategy_and_degradation_labels_are_stable() {
        assert_eq!(CowStrategy::AppleClonefile.label(), "apple_clonefile");
        assert_eq!(CowStrategy::LinuxReflink.label(), "linux_reflink");
        assert_eq!(CowStrategy::RecursiveCopy.label(), "recursive_copy");
        assert_eq!(
            CowDegradation::CrossDevice {
                strategy: CowStrategy::AppleClonefile
            }
            .reason(),
            "cross_device"
        );
        assert_eq!(
            CowDegradation::Unsupported {
                strategy: CowStrategy::LinuxReflink
            }
            .reason(),
            "unsupported"
        );
    }
}
