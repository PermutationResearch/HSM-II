//! A company's `hsmii_home` as a git repository a person can clone, pull and
//! push, with every governed workspace write committed under the writer's
//! name.
//!
//! The repository is non-bare with `receive.denyCurrentBranch=updateInstead`,
//! so `git push` from a clone updates the working tree in place when it is
//! clean. Every git call here shells out with a timeout, repository hooks
//! disabled, and the caller's ambient `GIT_*` environment removed. Calls for
//! one home are serialised in-process so an agent commit never races another
//! agent commit on `index.lock`; a concurrent human push that holds the lock
//! makes the commit fail visibly, and the next write to that path picks the
//! change up.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BLOB_BYTES: usize = 256 * 1024;
const COMMITTER_NAME: &str = "Company OS";
const COMMITTER_EMAIL: &str = "company-os@localhost";
/// Workspace trash and editor scratch never belong in history.
const GITIGNORE: &str = ".recycle/\n.DS_Store\n";

#[derive(Debug)]
pub(crate) struct GitError(pub(crate) String);

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

struct GitOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn home_locks() -> &'static Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn home_lock(home: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = home_locks().lock().unwrap_or_else(|e| e.into_inner());
    locks
        .entry(home.to_path_buf())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

async fn git(home: &Path, args: &[&str]) -> Result<GitOutput, GitError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(home)
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(["-c", "commit.gpgsign=false"])
        .arg("-c")
        .arg(format!("user.name={COMMITTER_NAME}"))
        .arg("-c")
        .arg(format!("user.email={COMMITTER_EMAIL}"))
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .kill_on_drop(true);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_")
            && key != "GIT_TERMINAL_PROMPT"
            && key != "GIT_CONFIG_NOSYSTEM"
        {
            command.env_remove(key);
        }
    }
    let output = tokio::time::timeout(GIT_TIMEOUT, command.output())
        .await
        .map_err(|_| GitError(format!("git {} timed out", args.first().unwrap_or(&""))))?
        .map_err(|e| GitError(format!("git could not start: {e}")))?;
    Ok(GitOutput {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    })
}

async fn git_ok(home: &Path, args: &[&str]) -> Result<String, GitError> {
    let out = git(home, args).await?;
    if out.success {
        Ok(out.stdout)
    } else {
        Err(GitError(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            truncate(&out.stderr, 500)
        )))
    }
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub(crate) fn is_repo(home: &Path) -> bool {
    home.join(".git").is_dir()
}

/// What `ensure_repo` found or did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RepoState {
    pub(crate) created: bool,
    pub(crate) head: Option<String>,
}

/// Make `home` a repository a person can push to. Idempotent: an existing
/// repository only has its push policy reasserted.
pub(crate) async fn ensure_repo(home: &Path, actor: &str) -> Result<RepoState, GitError> {
    let lock = home_lock(home);
    let _guard = lock.lock().await;
    let created = !is_repo(home);
    if created {
        git_ok(home, &["init", "--initial-branch=main"]).await?;
        let ignore = home.join(".gitignore");
        if !ignore.exists() {
            std::fs::write(&ignore, GITIGNORE)
                .map_err(|e| GitError(format!("could not write .gitignore: {e}")))?;
        }
    }
    git_ok(
        home,
        &["config", "receive.denyCurrentBranch", "updateInstead"],
    )
    .await?;
    if created {
        git_ok(home, &["add", "-A"]).await?;
        let author = author_arg(actor);
        git_ok(
            home,
            &[
                "commit",
                "--allow-empty",
                "--author",
                &author,
                "-m",
                "Company workspace opened for git",
            ],
        )
        .await?;
    }
    Ok(RepoState {
        created,
        head: head(home).await?,
    })
}

pub(crate) async fn head(home: &Path) -> Result<Option<String>, GitError> {
    let out = git(home, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    Ok(out.success.then_some(out.stdout).filter(|s| !s.is_empty()))
}

/// Commit exactly `rel_path` (a write, an upload, or a removal) under the
/// actor's name. Other uncommitted changes in the tree are left alone so they
/// are never attributed to this writer. Returns `None` when the path has no
/// change to record (for example an empty directory).
pub(crate) async fn commit_path(
    home: &Path,
    rel_path: &str,
    actor: &str,
    message: &str,
) -> Result<Option<String>, GitError> {
    let lock = home_lock(home);
    let _guard = lock.lock().await;
    git_ok(home, &["add", "-A", "--", rel_path]).await?;
    let staged = git(home, &["diff", "--cached", "--quiet", "--", rel_path]).await?;
    match staged.code {
        Some(0) => return Ok(None),
        Some(1) => {}
        _ => {
            return Err(GitError(format!(
                "git diff failed: {}",
                truncate(&staged.stderr, 500)
            )))
        }
    }
    let author = author_arg(actor);
    git_ok(
        home,
        &["commit", "--author", &author, "-m", message, "--", rel_path],
    )
    .await?;
    head(home).await
}

/// The blob id of `path` in the committed `HEAD`, or `None` when it is absent
/// (or the repository has no commits yet).
pub(crate) async fn head_blob(home: &Path, path: &str) -> Result<Option<String>, GitError> {
    let spec = format!("HEAD:{path}");
    let out = git(home, &["rev-parse", "--verify", "--quiet", &spec]).await?;
    Ok(out.success.then_some(out.stdout).filter(|s| !s.is_empty()))
}

pub(crate) async fn read_blob(home: &Path, blob: &str) -> Result<String, GitError> {
    let size: usize = git_ok(home, &["cat-file", "-s", blob])
        .await?
        .parse()
        .map_err(|_| GitError("git cat-file returned no size".into()))?;
    if size > MAX_BLOB_BYTES {
        return Err(GitError(format!(
            "blob {blob} is {size} bytes; the limit is {MAX_BLOB_BYTES}"
        )));
    }
    git_ok(home, &["cat-file", "blob", blob]).await
}

/// `Name <name@company-os.local>` with every character that could break the
/// author header removed. The actor is a principal name, not a mailbox.
fn author_arg(actor: &str) -> String {
    let name: String = actor
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"'))
        .take(120)
        .collect();
    let name = name.trim();
    let name = if name.is_empty() { "operator" } else { name };
    let local: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("{name} <{local}@company-os.local>")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_home() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("hsm-instance-git-")
            .tempdir()
            .expect("temp home")
    }

    async fn log_line(home: &Path) -> String {
        git_ok(home, &["log", "-1", "--format=%an|%s"])
            .await
            .expect("log")
    }

    #[tokio::test]
    async fn opening_a_workspace_commits_it_and_allows_push_to_the_checked_out_branch() {
        let home = scratch_home();
        std::fs::write(home.path().join("notes.md"), "hello").unwrap();
        let first = ensure_repo(home.path(), "owner").await.expect("init");
        assert!(first.created);
        assert!(first.head.is_some(), "initial commit exists");
        assert_eq!(
            log_line(home.path()).await,
            "owner|Company workspace opened for git"
        );
        let policy = git_ok(home.path(), &["config", "receive.denyCurrentBranch"])
            .await
            .unwrap();
        assert_eq!(policy, "updateInstead");
        let again = ensure_repo(home.path(), "owner").await.expect("reopen");
        assert!(!again.created);
        assert_eq!(again.head, first.head, "reopening does not commit");
    }

    #[tokio::test]
    async fn a_write_is_committed_alone_under_its_writer() {
        let home = scratch_home();
        ensure_repo(home.path(), "owner").await.unwrap();
        std::fs::create_dir_all(home.path().join("documents")).unwrap();
        std::fs::write(home.path().join("documents/plan.md"), "v1").unwrap();
        std::fs::write(home.path().join("stray.txt"), "someone else's edit").unwrap();

        let commit = commit_path(home.path(), "documents/plan.md", "specter", "write plan")
            .await
            .expect("commit")
            .expect("a change was recorded");
        assert_eq!(
            head(home.path()).await.unwrap().as_deref(),
            Some(commit.as_str())
        );
        assert_eq!(log_line(home.path()).await, "specter|write plan");
        let status = git_ok(home.path(), &["status", "--porcelain"])
            .await
            .unwrap();
        assert_eq!(status, "?? stray.txt", "unrelated edits stay uncommitted");

        let unchanged = commit_path(home.path(), "documents/plan.md", "specter", "noop")
            .await
            .expect("no-op");
        assert_eq!(unchanged, None);

        std::fs::remove_file(home.path().join("documents/plan.md")).unwrap();
        let removal = commit_path(home.path(), "documents/plan.md", "specter", "remove plan")
            .await
            .expect("removal");
        assert!(removal.is_some(), "a removal is recorded");
    }

    #[tokio::test]
    async fn the_schedule_is_read_from_the_committed_head_only() {
        let home = scratch_home();
        ensure_repo(home.path(), "owner").await.unwrap();
        assert_eq!(head_blob(home.path(), "schedule.yaml").await.unwrap(), None);
        std::fs::write(home.path().join("schedule.yaml"), "version: 1\n").unwrap();
        assert_eq!(
            head_blob(home.path(), "schedule.yaml").await.unwrap(),
            None,
            "an uncommitted file is not the schedule"
        );
        commit_path(home.path(), "schedule.yaml", "owner", "schedule")
            .await
            .unwrap();
        let blob = head_blob(home.path(), "schedule.yaml")
            .await
            .unwrap()
            .expect("committed blob");
        assert_eq!(read_blob(home.path(), &blob).await.unwrap(), "version: 1");
    }

    #[tokio::test]
    async fn a_clone_can_push_back_into_the_workspace() {
        let home = scratch_home();
        ensure_repo(home.path(), "owner").await.unwrap();
        let clone_parent = scratch_home();
        let clone = clone_parent.path().join("ws");
        let source = home.path().to_string_lossy().to_string();
        let clone_str = clone.to_string_lossy().to_string();
        git_ok(
            clone_parent.path(),
            &["clone", "--quiet", &source, &clone_str],
        )
        .await
        .expect("clone");
        std::fs::write(clone.join("schedule.yaml"), "version: 1\nrules: []\n").unwrap();
        git_ok(&clone, &["add", "schedule.yaml"]).await.unwrap();
        git_ok(&clone, &["commit", "-m", "add schedule"])
            .await
            .unwrap();
        git_ok(&clone, &["push", "--quiet", "origin", "main"])
            .await
            .expect("push into a clean workspace");
        assert_eq!(
            std::fs::read_to_string(home.path().join("schedule.yaml")).unwrap(),
            "version: 1\nrules: []\n",
            "updateInstead refreshed the working tree"
        );
        assert!(head_blob(home.path(), "schedule.yaml")
            .await
            .unwrap()
            .is_some());
    }

    #[test]
    fn author_names_cannot_break_the_author_header() {
        assert_eq!(author_arg("specter"), "specter <specter@company-os.local>");
        assert_eq!(
            author_arg("evil <x@y>\nCommitter: z"),
            "evil x@yCommitter: z <evil-x-ycommitter--z@company-os.local>"
        );
        assert_eq!(author_arg("  "), "operator <operator@company-os.local>");
    }
}
