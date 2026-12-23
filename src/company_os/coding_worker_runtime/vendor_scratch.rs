//! Per-run vendor CLI scratch trees and their crash recovery.
//!
//! The scratch tree is the CLI's HOME: it holds generated provider config, the
//! MCP evidence journal, and any staged subscription login. Normal settlement
//! and `Drop` remove it, but a process killed with SIGKILL runs neither. Each
//! run therefore holds an exclusive lock on a sibling `<scratch>.lock` file.
//! The OS releases that lock when the process dies, so a later run can tell an
//! orphaned tree from a live one without trusting pids. The lock lives beside
//! the tree, not inside it, because the sandboxed CLI can write inside it.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fs2::FileExt;
use uuid::Uuid;

const SCRATCH_PREFIX: &str = "hsm-vendor-scratch-";
/// Trees from before ownership locks existed carry no lock file; remove them
/// only once they are clearly abandoned.
const UNLOCKED_SCRATCH_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

fn lock_path(root: &Path) -> PathBuf {
    root.with_extension("lock")
}

fn is_scratch_name(name: &str) -> bool {
    name.strip_prefix(SCRATCH_PREFIX)
        .is_some_and(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The run's scratch tree. Removed by [`VendorScratch::cleanup`] or on drop.
pub(super) struct VendorScratch {
    root: PathBuf,
    owner_lock: Option<File>,
    cleaned: bool,
}

impl VendorScratch {
    /// Sweep orphaned trees under `temp_dir`, then create a fresh owned tree.
    pub(super) fn create(temp_dir: &Path) -> Result<Self, String> {
        let root = temp_dir.join(format!("{SCRATCH_PREFIX}{}", Uuid::new_v4().simple()));
        let owner_lock = take_owner_lock(&root)
            .map_err(|error| format!("scratch ownership lock failed: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if let Ok(lock_metadata) = owner_lock.metadata() {
                for removed in sweep_orphaned(temp_dir, lock_metadata.uid(), SystemTime::now()) {
                    tracing::info!(
                        target: "hsm_worker_receipts",
                        root = %removed.display(),
                        "removed orphaned vendor scratch"
                    );
                }
            }
        }
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        if let Err(error) = builder.create(&root) {
            let _ = std::fs::remove_file(lock_path(&root));
            return Err(error.to_string());
        }
        Ok(Self {
            root,
            owner_lock: Some(owner_lock),
            cleaned: false,
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn cleanup(&mut self) -> Result<(), String> {
        let metadata = match std::fs::symlink_metadata(&self.root) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("vendor scratch root could not be inspected".into()),
        };
        if let Some(metadata) = metadata {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err("vendor scratch root is not a regular directory".into());
            }
            std::fs::remove_dir_all(&self.root)
                .map_err(|_| "vendor scratch root could not be removed".to_string())?;
        }
        // Release ownership only after the tree is gone.
        drop(self.owner_lock.take());
        let _ = std::fs::remove_file(lock_path(&self.root));
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for VendorScratch {
    fn drop(&mut self) {
        if !self.cleaned {
            if let Err(error) = self.cleanup() {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    root = %self.root.display(),
                    %error,
                    "vendor scratch cleanup was not confirmed"
                );
            }
        }
    }
}

fn take_owner_lock(root: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(lock_path(root))?;
    file.try_lock_exclusive()?;
    Ok(file)
}

/// Remove scratch trees under `temp_dir` owned by `uid` whose owning process
/// is gone. Returns the removed roots.
#[cfg(unix)]
pub(super) fn sweep_orphaned(temp_dir: &Path, uid: u32, now: SystemTime) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;

    let Ok(entries) = std::fs::read_dir(temp_dir) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_scratch_name(&name) {
            continue;
        }
        let root = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&root) else {
            continue;
        };
        if !metadata.is_dir() || metadata.uid() != uid {
            continue;
        }
        let lock = lock_path(&root);
        match OpenOptions::new().write(true).open(&lock) {
            Ok(file) => {
                // A held lock means a live run, in this process or another.
                if file.try_lock_exclusive().is_err() {
                    continue;
                }
                if std::fs::remove_dir_all(&root).is_ok() {
                    let _ = std::fs::remove_file(&lock);
                    removed.push(root);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let abandoned = metadata
                    .modified()
                    .ok()
                    .and_then(|modified| now.duration_since(modified).ok())
                    .is_some_and(|age| age >= UNLOCKED_SCRATCH_MAX_AGE);
                if abandoned && std::fs::remove_dir_all(&root).is_ok() {
                    removed.push(root);
                }
            }
            Err(_) => {}
        }
    }
    removed
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt as _;

    fn own_uid(dir: &Path) -> u32 {
        std::fs::metadata(dir).expect("temp dir metadata").uid()
    }

    fn scratch(dir: &Path, id: &str) -> PathBuf {
        let root = dir.join(format!("{SCRATCH_PREFIX}{id}"));
        std::fs::create_dir(&root).expect("create scratch");
        std::fs::write(root.join("auth.json"), "{\"refresh_token\":\"copied\"}")
            .expect("stage credential copy");
        root
    }

    #[test]
    fn sweep_removes_only_trees_whose_owner_is_gone() {
        let temp = tempfile::tempdir().expect("temp dir");
        let dir = temp.path();
        let now = SystemTime::now();

        // Crashed run: lock file present, nobody holds it.
        let crashed = scratch(dir, "aa01");
        std::fs::write(lock_path(&crashed), "").expect("crashed lock file");

        // Live run: the lock is held through a separate open file.
        let live = scratch(dir, "bb02");
        let held = take_owner_lock(&live).expect("live lock");

        // Pre-lock trees: one fresh, one two days old.
        let fresh_unlocked = scratch(dir, "cc03");
        let old_unlocked = scratch(dir, "dd04");
        let two_days_ago = now - Duration::from_secs(2 * 24 * 60 * 60);
        File::open(&old_unlocked)
            .and_then(|handle| handle.set_modified(two_days_ago))
            .expect("age the unlocked tree");

        let unrelated = dir.join("hsm-vendor-scratch-not-hex");
        std::fs::create_dir(&unrelated).expect("unrelated dir");

        let mut removed = sweep_orphaned(dir, own_uid(dir), now);
        removed.sort();
        let mut expected = vec![crashed.clone(), old_unlocked.clone()];
        expected.sort();

        assert_eq!(removed, expected);
        assert!(
            !lock_path(&crashed).exists(),
            "the crashed run's lock file is removed"
        );
        assert!(live.exists(), "a live run's scratch survives");
        assert!(fresh_unlocked.exists(), "a fresh unlocked tree survives");
        assert!(unrelated.exists(), "non-scratch names are ignored");
        drop(held);
    }

    #[test]
    fn sweep_ignores_trees_owned_by_another_user() {
        let temp = tempfile::tempdir().expect("temp dir");
        let dir = temp.path();
        let crashed = scratch(dir, "ee05");
        std::fs::write(lock_path(&crashed), "").expect("lock file");

        let removed = sweep_orphaned(dir, own_uid(dir).wrapping_add(1), SystemTime::now());

        assert!(removed.is_empty());
        assert!(crashed.exists());
    }

    #[test]
    fn owned_scratch_is_protected_while_alive_and_fully_removed_on_cleanup() {
        let temp = tempfile::tempdir().expect("temp dir");
        let mut run = VendorScratch::create(temp.path()).expect("create scratch");
        let root = run.root().to_path_buf();

        let swept = sweep_orphaned(temp.path(), own_uid(temp.path()), SystemTime::now());
        assert!(
            swept.is_empty(),
            "a live run's own scratch must not be swept"
        );

        run.cleanup().expect("cleanup");
        assert!(!root.exists());
        assert!(!lock_path(&root).exists());
    }
}
