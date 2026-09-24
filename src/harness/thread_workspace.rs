//! Per-thread workspace roots for tool FS isolation (long-horizon phase 4).
//!
//! When enabled (`HSM_THREAD_WORKSPACE=1`), relative paths and `.` in file/shell tools resolve under
//! `<appliance_home>/workspaces/<sanitized_thread_id>/`. Absolute paths are only allowed if they
//! stay under that directory after lexical normalization.
//!
//! The active workspace is process-global (single-flight personal agent assumption). HTTP uploads
//! use the same layout via [`crate::harness::thread_workspace::workspace_dirs`].

use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

/// Root for workspaces + default skill install target (override with `HSM_APPLIANCE_HOME`).
pub fn appliance_home() -> PathBuf {
    std::env::var("HSM_APPLIANCE_HOME")
        .ok()
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".hsmii")))
        .unwrap_or_else(|| PathBuf::from(".hsmii"))
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

/// When true, [`activate_thread_workspace`] and path resolution apply.
pub fn thread_workspace_enabled() -> bool {
    env_truthy("HSM_THREAD_WORKSPACE")
}

static TOOL_WORKSPACE_ROOT_REQUIRED: AtomicBool = AtomicBool::new(false);

/// Refuse tool filesystem paths whenever no workspace root is active.
///
/// `hsm_console` calls this at boot: a server turn without a root would
/// otherwise resolve model-supplied paths against the whole host, where only a
/// short home-directory blocklist stood between a `read` and operator
/// credentials. Local tools may opt out with `HSM_THREAD_WORKSPACE_STRICT=0`.
pub fn require_tool_workspace_root() {
    TOOL_WORKSPACE_ROOT_REQUIRED.store(true, Ordering::Release);
}

/// Whether a path may be resolved against the host when no root is active.
fn rootless_resolution_refused(strict_env: Option<&str>, process_requires_root: bool) -> bool {
    match strict_env.map(str::trim) {
        Some(value) if value == "0" || value.eq_ignore_ascii_case("false") => false,
        Some(value)
            if value == "1"
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("yes") =>
        {
            true
        }
        _ => process_requires_root,
    }
}

static ACTIVE_ROOT: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

tokio::task_local! {
    static TASK_LOCAL_ROOT: PathBuf;
}

fn active_slot() -> &'static RwLock<Option<PathBuf>> {
    ACTIVE_ROOT.get_or_init(|| RwLock::new(None))
}

/// `(workspace_root, uploads_dir, artifacts_dir)` for a thread id (no I/O).
pub fn workspace_dirs(appliance_home: &Path, thread_id: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = appliance_home
        .join("workspaces")
        .join(sanitize_thread_id(thread_id));
    (root.clone(), root.join("uploads"), root.join("artifacts"))
}

pub fn sanitize_thread_id(raw: &str) -> String {
    let mut s = String::new();
    for ch in raw.chars().take(128) {
        match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => s.push(ch),
            _ => s.push('_'),
        }
    }
    if s.is_empty() {
        s = "default".into();
    }
    // Preserve readability while avoiding collisions from normalization.
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("{s}-{}", &digest[..10])
}

/// Ensure workspace + `uploads/` + `artifacts/` exist. Returns the workspace root.
pub async fn ensure_thread_workspace_on_disk(
    appliance_home: &Path,
    thread_id: &str,
) -> std::io::Result<PathBuf> {
    let (root, uploads, artifacts) = workspace_dirs(appliance_home, thread_id);
    tokio::fs::create_dir_all(&uploads).await?;
    tokio::fs::create_dir_all(&artifacts).await?;
    Ok(root)
}

/// Set the process-global active workspace root (used by tools). No-op if disabled by env.
pub fn activate_thread_workspace(thread_id: &str) -> std::io::Result<()> {
    if TASK_LOCAL_ROOT.try_with(|_| ()).is_ok() {
        return Ok(());
    }
    if !thread_workspace_enabled() {
        return Ok(());
    }
    let home = appliance_home();
    let (root, uploads, artifacts) = workspace_dirs(&home, thread_id);
    std::fs::create_dir_all(&uploads)?;
    std::fs::create_dir_all(&artifacts)?;
    *active_slot().write().expect("workspace lock poisoned") = Some(root);
    Ok(())
}

/// Force tool FS resolution (`resolve_tool_fs_path`) to this directory for the current turn.
///
/// Used by Company OS `execute-worker` so `read`/`grep`/`bash` see the **task workspace** (repo
/// checkout or `workspace_attachment_paths`) instead of an empty `workspaces/<id>/` sandbox.
/// Cleared by [`HarnessTurnCleanup`] / [`deactivate_thread_workspace`].
pub fn activate_thread_workspace_at(root: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    let root = root.as_ref();
    if !root.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "thread workspace root is not a directory: {}",
                root.display()
            ),
        ));
    }
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Ok(scoped_root) = TASK_LOCAL_ROOT.try_with(Clone::clone) {
        if scoped_root != canonical {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "cannot replace scoped tool workspace {} with {}",
                    scoped_root.display(),
                    canonical.display()
                ),
            ));
        }
        return Ok(canonical);
    }
    *active_slot().write().expect("workspace lock poisoned") = Some(canonical.clone());
    Ok(canonical)
}

pub fn deactivate_thread_workspace() {
    if TASK_LOCAL_ROOT.try_with(|_| ()).is_ok() {
        return;
    }
    if let Ok(mut g) = active_slot().write() {
        *g = None;
    }
}

pub fn current_root() -> Option<PathBuf> {
    TASK_LOCAL_ROOT
        .try_with(Clone::clone)
        .ok()
        .or_else(|| active_slot().read().ok().and_then(|g| g.clone()))
}

/// Scope filesystem tools to one canonical workspace for the lifetime of an
/// async operation. This takes precedence over the legacy process-global root.
pub async fn with_tool_workspace_root<F>(root: PathBuf, future: F) -> F::Output
where
    F: std::future::Future,
{
    let canonical = root.canonicalize().unwrap_or(root);
    TASK_LOCAL_ROOT.scope(canonical, future).await
}

fn lexical_normalize(path: PathBuf) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(p) => out.push(Component::Prefix(p)),
            Component::RootDir => {
                out.push(Component::RootDir);
            }
            Component::Normal(n) => out.push(n),
        }
    }
    out
}

fn canonicalize_existing_or_parent(path: &Path) -> Result<PathBuf, String> {
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(
                    existing
                        .file_name()
                        .ok_or_else(|| format!("path has no file name: {}", existing.display()))?
                        .to_os_string(),
                );
                existing = existing
                    .parent()
                    .ok_or_else(|| format!("path has no parent: {}", existing.display()))?;
            }
            Err(error) => return Err(format!("inspect path {}: {error}", existing.display())),
        }
    }
    let mut resolved = existing
        .canonicalize()
        .map_err(|error| format!("canonicalize path {}: {error}", existing.display()))?;
    for component in missing.into_iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}

/// Returns true if `candidate` is `base` or a path inside it (lexical, no symlink chase).
fn is_subpath(base: &Path, candidate: &Path) -> bool {
    let mut bc = base.components();
    let mut cc = candidate.components();
    loop {
        match (bc.next(), cc.next()) {
            (None, None) => return true,
            (None, Some(_)) => return true,
            (Some(_), None) => return false,
            (Some(a), Some(b)) if a == b => continue,
            _ => return false,
        }
    }
}

/// Resolve a user-supplied path for sandboxed tools, confined to the active
/// workspace root. Without a root the path is refused when the process requires
/// one ([`require_tool_workspace_root`]) or `HSM_THREAD_WORKSPACE_STRICT=1`;
/// otherwise it resolves on the host behind the credential blocklists.
pub fn resolve_tool_fs_path(user_path: &str) -> Result<PathBuf, String> {
    let t = user_path.trim();
    if t.is_empty() {
        return Err("path is empty".into());
    }

    let Some(base) = current_root() else {
        let strict_env = std::env::var("HSM_THREAD_WORKSPACE_STRICT").ok();
        if rootless_resolution_refused(
            strict_env.as_deref(),
            TOOL_WORKSPACE_ROOT_REQUIRED.load(Ordering::Acquire),
        ) {
            return Err(
                "no workspace is active for this run, so tool file paths are refused".into(),
            );
        }
        let p = crate::tools::security::expand_user_path_hint(t);
        crate::tools::security::deny_sensitive_tool_path(&p)?;
        crate::tools::security::deny_untrusted_workspace_path(&p)?;
        return Ok(p);
    };

    let candidate_lexical = if t == "." {
        base.clone()
    } else if Path::new(t).is_absolute() {
        lexical_normalize(PathBuf::from(t))
    } else {
        lexical_normalize(base.join(t))
    };

    let base_norm = base
        .canonicalize()
        .map_err(|e| format!("canonicalize workspace root {}: {e}", base.display()))?;
    let candidate = canonicalize_existing_or_parent(&candidate_lexical)?;
    if !is_subpath(&base_norm, &candidate) {
        return Err(format!(
            "path escapes thread workspace (allowed under {})",
            base_norm.display()
        ));
    }
    // A root at or above the home directory would otherwise expose the
    // approval store and operator secrets under ~/.hsmii.
    crate::tools::security::deny_sensitive_tool_path(&candidate)?;
    crate::tools::security::deny_untrusted_workspace_path(&candidate)?;

    Ok(candidate)
}

/// Clears harness tool context + workspace on drop (personal agent single turn).
///
/// Stores the registry address as `usize` so the enclosing async `handle_message` future stays
/// [`Send`] (required by `tokio::spawn` callers). The address is only dereferenced on [`Drop`]
/// before `handle_message` returns, while `registry` remains live.
pub struct HarnessTurnCleanup {
    tr: usize,
}

impl HarnessTurnCleanup {
    pub fn new(registry: &mut crate::tools::ToolRegistry) -> Self {
        Self {
            tr: registry as *mut crate::tools::ToolRegistry as usize,
        }
    }
}

impl Drop for HarnessTurnCleanup {
    fn drop(&mut self) {
        let tr = self.tr as *mut crate::tools::ToolRegistry;
        // SAFETY: see struct note — same as `new`, valid until end of `handle_message`.
        unsafe {
            (*tr).set_harness_context(None);
            (*tr).set_principal_scope_enforcement(false);
        }
        deactivate_thread_workspace();
    }
}

#[cfg(test)]
mod task_local_workspace_tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn concurrent_tool_workspace_roots_do_not_cross_contaminate() {
        let first_root =
            std::env::temp_dir().join(format!("hsm-workspace-a-{}", uuid::Uuid::new_v4()));
        let second_root =
            std::env::temp_dir().join(format!("hsm-workspace-b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&first_root).expect("create first root");
        std::fs::create_dir_all(&second_root).expect("create second root");
        let first_expected = first_root.canonicalize().expect("canonical first");
        let second_expected = second_root.canonicalize().expect("canonical second");

        let first = tokio::spawn(with_tool_workspace_root(first_root.clone(), async {
            tokio::task::yield_now().await;
            resolve_tool_fs_path(".").expect("resolve first")
        }));
        let second = tokio::spawn(with_tool_workspace_root(second_root.clone(), async {
            tokio::task::yield_now().await;
            resolve_tool_fs_path(".").expect("resolve second")
        }));
        let (first, second) = tokio::join!(first, second);
        assert_eq!(first.expect("first joins"), first_expected);
        assert_eq!(second.expect("second joins"), second_expected);

        let _ = std::fs::remove_dir_all(first_root);
        let _ = std::fs::remove_dir_all(second_root);
    }

    #[tokio::test]
    async fn scoped_turn_activation_and_cleanup_do_not_mutate_legacy_global_root() {
        let legacy_root =
            std::env::temp_dir().join(format!("hsm-workspace-legacy-{}", uuid::Uuid::new_v4()));
        let first_root =
            std::env::temp_dir().join(format!("hsm-workspace-scoped-a-{}", uuid::Uuid::new_v4()));
        let second_root =
            std::env::temp_dir().join(format!("hsm-workspace-scoped-b-{}", uuid::Uuid::new_v4()));
        for root in [&legacy_root, &first_root, &second_root] {
            std::fs::create_dir_all(root).expect("create workspace root");
        }
        let legacy_expected = legacy_root.canonicalize().expect("canonical legacy root");
        let first_expected = first_root.canonicalize().expect("canonical first root");
        let second_expected = second_root.canonicalize().expect("canonical second root");
        let previous_global = active_slot()
            .write()
            .expect("workspace lock poisoned")
            .replace(legacy_expected.clone());
        let barrier = Arc::new(tokio::sync::Barrier::new(2));

        let run_scoped_turn = |root: PathBuf, barrier: Arc<tokio::sync::Barrier>| async move {
            with_tool_workspace_root(root.clone(), async move {
                activate_thread_workspace_at(&root).expect("activate scoped workspace");
                barrier.wait().await;
                deactivate_thread_workspace();
                current_root().expect("scoped workspace remains active")
            })
            .await
        };
        let first = tokio::spawn(run_scoped_turn(first_root.clone(), barrier.clone()));
        let second = tokio::spawn(run_scoped_turn(second_root.clone(), barrier));
        let (first, second) = tokio::join!(first, second);
        let global_after = current_root();
        *active_slot().write().expect("workspace lock poisoned") = previous_global;

        assert_eq!(first.expect("first joins"), first_expected);
        assert_eq!(second.expect("second joins"), second_expected);
        assert_eq!(global_after, Some(legacy_expected));

        for root in [legacy_root, first_root, second_root] {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn rootless_paths_follow_the_process_requirement_unless_env_overrides() {
        assert!(
            rootless_resolution_refused(None, true),
            "hsm_console refuses"
        );
        assert!(
            !rootless_resolution_refused(None, false),
            "local tools resolve"
        );
        assert!(
            !rootless_resolution_refused(Some("0"), true),
            "explicit opt-out"
        );
        assert!(
            rootless_resolution_refused(Some("1"), false),
            "explicit strict"
        );
        assert!(rootless_resolution_refused(Some(" yes "), false));
    }

    #[tokio::test]
    async fn rootless_host_fallback_still_refuses_agent_credential_directories() {
        let base = std::env::temp_dir().join(format!("hsm-rootless-{}", uuid::Uuid::new_v4()));
        for relative in [
            ".codex/auth.json",
            ".claude/settings.json",
            ".git/config",
            ".env.local",
        ] {
            let path = base.join(relative);
            assert!(
                resolve_tool_fs_path(&path.to_string_lossy()).is_err(),
                "{relative} must be refused without a workspace root"
            );
        }
    }

    #[tokio::test]
    async fn task_workspace_never_exposes_checkout_credentials() {
        let root =
            std::env::temp_dir().join(format!("hsm-workspace-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".git")).expect("create git directory");
        std::fs::create_dir_all(root.join(".claude")).expect("create claude directory");
        std::fs::write(root.join(".env"), "TOKEN=secret").expect("write env");
        std::fs::write(root.join(".env.local"), "TOKEN=secret").expect("write local env");
        std::fs::write(root.join(".env.example"), "TOKEN=placeholder").expect("write example");
        std::fs::write(root.join(".git/config"), "credential=secret").expect("write git config");
        std::fs::write(
            root.join(".claude/settings.local.json"),
            "credential=secret",
        )
        .expect("write claude settings");

        with_tool_workspace_root(root.clone(), async {
            assert!(resolve_tool_fs_path(".env").is_err());
            assert!(resolve_tool_fs_path(".env.local").is_err());
            assert!(resolve_tool_fs_path(".git/config").is_err());
            assert!(resolve_tool_fs_path(".claude/settings.local.json").is_err());
            assert!(resolve_tool_fs_path(".env.example").is_ok());
        })
        .await;

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn resolves_nested_new_paths_without_allowing_symlink_escape() {
        let root = tempfile::tempdir().expect("workspace");
        let outside = tempfile::tempdir().expect("outside");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape"))
            .expect("outside symlink");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path().join("missing"), root.path().join("dangling"))
            .expect("dangling symlink");

        with_tool_workspace_root(root.path().to_path_buf(), async {
            let resolved = resolve_tool_fs_path("new/deep/file.txt").expect("nested new path");
            assert_eq!(
                resolved,
                root.path()
                    .canonicalize()
                    .expect("canonical workspace")
                    .join("new/deep/file.txt")
            );
            #[cfg(unix)]
            assert!(resolve_tool_fs_path("escape/new/deep/file.txt").is_err());
            #[cfg(unix)]
            assert!(resolve_tool_fs_path("dangling/new/deep/file.txt").is_err());
        })
        .await;
    }

    #[tokio::test]
    async fn home_rooted_workspace_still_refuses_the_approval_store_and_secrets() {
        if crate::tools::security::sensitive_paths_allowed() {
            return;
        }
        let Some(home) = dirs::home_dir() else {
            return;
        };
        with_tool_workspace_root(home, async {
            for relative in [
                ".hsmii/runtime/approvals.json",
                ".hsmii/company-os-operator.secret",
            ] {
                assert!(
                    resolve_tool_fs_path(relative).is_err(),
                    "{relative} must be refused even when the workspace root is the home directory"
                );
            }
        })
        .await;
    }
}
