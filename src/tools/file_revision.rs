//! Cooperative file publication fence for native tools and governed hashline.
//!
//! Lock a stable, path-derived record outside the workspace, not the replaceable
//! file inode. The lock survives atomic replacement without serializing siblings.
//! Callers still own authorization, containment, and sandbox publication.
//! Ancestors must remain trusted/stable; shell, hard-link aliases, network filesystems
//! without reliable flock, and other nonparticipating writers are NOT fenced here.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug)]
pub struct RevisionError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for RevisionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for RevisionError {}

fn refusal(code: &'static str, message: impl Into<String>) -> RevisionError {
    RevisionError {
        code,
        message: message.into(),
    }
}
fn io_error(error: io::Error) -> RevisionError {
    refusal("file_revision_io", error.to_string())
}

pub fn expected_revision(parameters: &Value) -> Result<Option<&str>, RevisionError> {
    if let Some(value) = parameters.get("expected_file_digest") {
        return value
            .as_str()
            .map(str::trim)
            .filter(|digest| !digest.is_empty())
            .map(Some)
            .ok_or_else(|| {
                refusal(
                    "file_revision_invalid",
                    "expected_file_digest must be a non-empty string",
                )
            });
    }
    let Some(receipt) = parameters.get("read_receipt") else {
        return Ok(None);
    };
    receipt
        .get("file_digest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|digest| !digest.is_empty())
        .map(Some)
        .ok_or_else(|| {
            refusal(
                "file_revision_invalid",
                "read_receipt.file_digest must be a non-empty string",
            )
        })
}

pub fn require_revision(
    current: Option<&[u8]>,
    expected: Option<&str>,
) -> Result<(), RevisionError> {
    match (current, expected) {
        (Some(bytes), Some(expected)) if hsm_hashline::file_digest(bytes) == expected => Ok(()),
        (None, None) => Ok(()),
        (Some(_), None) => Err(refusal(
            "file_revision_required",
            "read the file and supply expected_file_digest before overwriting or editing",
        )),
        _ => Err(refusal(
            "file_revision_conflict",
            "the expected revision is no longer current; reread and resolve the change",
        )),
    }
}

pub struct PublicationGuard {
    directory: File,
    lock: File,
    parent: PathBuf,
    path: PathBuf,
}

impl PublicationGuard {
    #[cfg(unix)]
    pub fn acquire(path: &Path) -> Result<Self, RevisionError> {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
        let parent = fs::canonicalize(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
        .map_err(io_error)?;
        let name = path
            .file_name()
            .ok_or_else(|| refusal("file_revision_io", "file name required"))?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent)
            .map_err(io_error)?;
        let lock_root = PathBuf::from(format!("/tmp/hsm-file-revision-{}", unsafe {
            libc::geteuid()
        }));
        match fs::DirBuilder::new().mode(0o700).create(&lock_root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
        let lock_metadata = fs::symlink_metadata(&lock_root).map_err(io_error)?;
        if !lock_metadata.is_dir()
            || lock_metadata.file_type().is_symlink()
            || lock_metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(refusal(
                "file_revision_io",
                "publication lock namespace is not a private owned directory",
            ));
        }
        fs::set_permissions(&lock_root, fs::Permissions::from_mode(0o700)).map_err(io_error)?;
        let lock_directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_root)
            .map_err(io_error)?;
        let canonical_path = parent.join(name);
        let lock_name = hsm_hashline::file_digest(canonical_path.as_os_str().as_bytes());
        let lock_name = CString::new(lock_name.replace(':', "-"))
            .map_err(|_| refusal("file_revision_io", "invalid publication lock name"))?;
        let lock_fd = unsafe {
            libc::openat(
                lock_directory.as_raw_fd(),
                lock_name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if lock_fd < 0 {
            return Err(io_error(io::Error::last_os_error()));
        }
        let lock = unsafe { File::from_raw_fd(lock_fd) };
        // Nonblocking: never park an async executor thread waiting for another edit.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            return Err(if error.kind() == io::ErrorKind::WouldBlock {
                refusal(
                    "file_revision_busy",
                    "another publication owns this file; retry after it completes",
                )
            } else {
                io_error(error)
            });
        }
        let guard = Self {
            path: canonical_path,
            parent,
            directory,
            lock,
        };
        guard.verify_path()?;
        Ok(guard)
    }

    #[cfg(not(unix))]
    pub fn acquire(_: &Path) -> Result<Self, RevisionError> {
        Err(refusal(
            "file_revision_unsupported",
            "cooperative publication requires Unix flock",
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn verify_path(&self) -> Result<(), RevisionError> {
        let _held_lock = &self.lock;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = self.directory.metadata().map_err(io_error)?;
            let visible = fs::symlink_metadata(&self.parent).map_err(io_error)?;
            if !visible.is_dir() || held.dev() != visible.dev() || held.ino() != visible.ino() {
                return Err(refusal(
                    "file_revision_conflict",
                    "publication directory identity changed",
                ));
            }
        }
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) if !metadata.is_file() => Err(refusal(
                "file_revision_conflict",
                "publication target must be a regular file, not a symlink or special file",
            )),
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        }
    }

    pub fn read(&self, max_bytes: u64) -> Result<Option<Vec<u8>>, RevisionError> {
        #[cfg(unix)]
        let file = match self.open_current_regular_file()? {
            Some(file) => file,
            None => return Ok(None),
        };
        #[cfg(not(unix))]
        let file = match {
            self.verify_path()?;
            OpenOptions::new().read(true).open(&self.path)
        } {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() || metadata.len() > max_bytes {
            return Err(refusal(
                "file_revision_io",
                "target is not a bounded regular file",
            ));
        }
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() as u64 > max_bytes {
            return Err(refusal(
                "file_revision_io",
                "file grew beyond the read limit",
            ));
        }
        Ok(Some(bytes))
    }

    /// Read metadata through the held parent directory descriptor. This is
    /// deliberately regular-file-only: directory metadata needs a separate
    /// descriptor-safe publication protocol rather than a path-level chmod.
    #[cfg(unix)]
    pub fn regular_file_metadata(&self) -> Result<fs::Metadata, RevisionError> {
        let file = self
            .open_current_regular_file()?
            .ok_or_else(|| refusal("file_revision_conflict", "publication target is absent"))?;
        file.metadata().map_err(io_error)
    }

    #[cfg(not(unix))]
    pub fn regular_file_metadata(&self) -> Result<fs::Metadata, RevisionError> {
        let _ = self;
        Err(refusal(
            "file_revision_unsupported",
            "descriptor-safe metadata publication requires Unix",
        ))
    }

    /// Publish a Unix mode through the same held directory/target descriptor
    /// used to fence content publication.  A path-level `set_permissions`
    /// after a prior `lstat` could chmod a replacement or a symlink target.
    #[cfg(unix)]
    pub fn set_unix_mode(&self, mode: u32) -> Result<(), RevisionError> {
        use std::os::fd::AsRawFd;

        if mode > 0o7777 {
            return Err(refusal(
                "file_revision_invalid",
                "Unix mode must fit within 0o7777",
            ));
        }
        let file = self
            .open_current_regular_file()?
            .ok_or_else(|| refusal("file_revision_conflict", "publication target is absent"))?;
        if unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) } != 0 {
            return Err(io_error(io::Error::last_os_error()));
        }
        // Detect a non-cooperating replacement after the descriptor mutation.
        // The old inode may have been changed, but we must not claim that the
        // visible workspace target received the requested mode.
        self.ensure_descriptor_is_current(&file)?;
        Ok(())
    }

    /// Re-read the held regular-file descriptor, verify the supplied content
    /// revision, then change its mode. This closes the gap between an async
    /// policy check and the descriptor-level chmod: a replacement with other
    /// bytes is refused instead of inheriting an old precondition.
    #[cfg(unix)]
    pub fn set_unix_mode_if_revision(
        &self,
        max_bytes: u64,
        expected_digest: &str,
        mode: u32,
    ) -> Result<(), RevisionError> {
        use std::os::fd::AsRawFd;

        if mode > 0o7777 {
            return Err(refusal(
                "file_revision_invalid",
                "Unix mode must fit within 0o7777",
            ));
        }
        let mut file = self
            .open_current_regular_file()?
            .ok_or_else(|| refusal("file_revision_conflict", "publication target is absent"))?;
        let metadata = file.metadata().map_err(io_error)?;
        if metadata.len() > max_bytes {
            return Err(refusal(
                "file_revision_io",
                "target is not a bounded regular file",
            ));
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() as u64 > max_bytes {
            return Err(refusal(
                "file_revision_io",
                "file grew beyond the read limit",
            ));
        }
        require_revision(Some(&bytes), Some(expected_digest))?;
        if unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) } != 0 {
            return Err(io_error(io::Error::last_os_error()));
        }
        self.ensure_descriptor_is_current(&file)?;
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn set_unix_mode_if_revision(
        &self,
        _max_bytes: u64,
        _expected_digest: &str,
        _mode: u32,
    ) -> Result<(), RevisionError> {
        Err(refusal(
            "file_revision_unsupported",
            "descriptor-safe metadata publication requires Unix",
        ))
    }

    #[cfg(not(unix))]
    pub fn set_unix_mode(&self, _mode: u32) -> Result<(), RevisionError> {
        Err(refusal(
            "file_revision_unsupported",
            "descriptor-safe metadata publication requires Unix",
        ))
    }

    #[cfg(unix)]
    fn open_current_regular_file(&self) -> Result<Option<File>, RevisionError> {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;

        self.verify_path()?;
        let name = self
            .path
            .file_name()
            .ok_or_else(|| refusal("file_revision_io", "file name required"))?;
        let name = CString::new(name.as_bytes())
            .map_err(|_| refusal("file_revision_io", "file name contains a NUL byte"))?;
        let fd = unsafe {
            libc::openat(
                self.directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(io_error(error))
            };
        }
        let file = unsafe { File::from_raw_fd(fd) };
        self.ensure_descriptor_is_current(&file)?;
        Ok(Some(file))
    }

    #[cfg(unix)]
    fn ensure_descriptor_is_current(&self, file: &File) -> Result<(), RevisionError> {
        use std::os::unix::fs::MetadataExt;

        let held = file.metadata().map_err(io_error)?;
        let visible = fs::symlink_metadata(&self.path).map_err(io_error)?;
        if !held.is_file()
            || !visible.is_file()
            || held.dev() != visible.dev()
            || held.ino() != visible.ino()
        {
            return Err(refusal(
                "file_revision_conflict",
                "publication target identity changed",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_survives_file_replacement_across_processes() {
        const CHILD_PATH: &str = "HSM_REVISION_LOCK_TEST_CHILD_PATH";
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let error = PublicationGuard::acquire(Path::new(&path))
                .err()
                .expect("second process acquired publication lock");
            assert_eq!(error.code, "file_revision_busy");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        fs::write(&path, b"old").unwrap();
        let guard = PublicationGuard::acquire(&path).unwrap();
        let staged = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(staged.path(), b"new").unwrap();
        staged.persist(&path).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "guard_survives_file_replacement_across_processes",
                "--nocapture",
            ])
            .env(CHILD_PATH, &path)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        assert_eq!(guard.read(100).unwrap().unwrap(), b"new");
        drop(guard);
        assert!(PublicationGuard::acquire(&path).is_ok());
    }

    #[test]
    fn sibling_files_do_not_share_a_publication_lock() {
        const CHILD_PATH: &str = "HSM_REVISION_SIBLING_LOCK_TEST_CHILD_PATH";
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            PublicationGuard::acquire(Path::new(&path))
                .expect("sibling target inherited a directory-wide lock");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.md");
        let sibling = dir.path().join("second.md");
        fs::write(&first, b"first").unwrap();
        fs::write(&sibling, b"second").unwrap();
        let _guard = PublicationGuard::acquire(&first).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "sibling_files_do_not_share_a_publication_lock",
                "--nocapture",
            ])
            .env(CHILD_PATH, &sibling)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
    }

    #[test]
    fn deleted_revision_is_not_permission_to_recreate() {
        let error = require_revision(None, Some(&hsm_hashline::file_digest(b"old"))).unwrap_err();
        assert_eq!(error.code, "file_revision_conflict");
    }

    #[test]
    fn malformed_explicit_revision_never_falls_back_to_a_receipt() {
        let digest = hsm_hashline::file_digest(b"current");
        let parameters = serde_json::json!({
            "expected_file_digest": 7,
            "read_receipt": { "file_digest": digest }
        });
        let error = expected_revision(&parameters).unwrap_err();
        assert_eq!(error.code, "file_revision_invalid");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_without_reading_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("private");
        fs::write(&target, b"untouched").unwrap();
        let link = dir.path().join("handbook.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = PublicationGuard::acquire(&link)
            .err()
            .expect("symlink accepted");
        assert_eq!(error.code, "file_revision_conflict");
        assert_eq!(fs::read(target).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn descriptor_fenced_mode_change_updates_only_a_regular_file() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.sh");
        fs::write(&path, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        let guard = PublicationGuard::acquire(&path).unwrap();
        let digest = hsm_hashline::file_digest(b"#!/bin/sh\n");
        guard
            .set_unix_mode_if_revision(1024, &digest, 0o755)
            .unwrap();
        assert_eq!(
            guard.regular_file_metadata().unwrap().mode() & 0o7777,
            0o755
        );

        let error = PublicationGuard::acquire(dir.path())
            .err()
            .expect("a directory was accepted as a metadata publication target");
        assert_eq!(error.code, "file_revision_conflict");
    }
}
