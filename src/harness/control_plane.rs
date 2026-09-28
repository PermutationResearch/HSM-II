//! Runtime control-plane configuration for approvals, plugins, and resume storage.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct ApprovalConfig {
    pub store_path: PathBuf,
    pub interactive: bool,
}

#[derive(Clone, Debug)]
pub struct PluginConfig {
    pub manifest_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub allow_unsigned: bool,
}

#[derive(Clone, Debug)]
pub struct ResumeConfig {
    pub checkpoint_dir: PathBuf,
    pub session_map_path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    pub state_dir: PathBuf,
    pub approvals: ApprovalConfig,
    pub plugins: PluginConfig,
    pub resume: ResumeConfig,
}

impl RuntimeConfig {
    pub fn from_env() -> Self {
        let state_dir = std::env::var("HSM_RUNTIME_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                default_state_dir(
                    std::env::var_os("HSMII_HOME").map(PathBuf::from),
                    std::env::var_os("HOME").map(PathBuf::from),
                )
            });
        let checkpoint_dir = std::env::var("HSM_HARNESS_CHECKPOINT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| state_dir.join("checkpoints"));
        Self {
            approvals: ApprovalConfig {
                store_path: std::env::var("HSM_APPROVAL_STORE")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| state_dir.join("approvals.json")),
                interactive: std::env::var("HSM_APPROVAL_INTERACTIVE")
                    .ok()
                    .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
                    .unwrap_or(true),
            },
            plugins: PluginConfig {
                manifest_dir: std::env::var("HSM_PLUGIN_MANIFEST_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| state_dir.join("plugins")),
                cache_dir: std::env::var("HSM_PLUGIN_CACHE_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| state_dir.join("plugin_cache")),
                allow_unsigned: std::env::var("HSM_PLUGIN_ALLOW_UNSIGNED")
                    .ok()
                    .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
                    .unwrap_or(false),
            },
            resume: ResumeConfig {
                checkpoint_dir,
                session_map_path: std::env::var("HSM_RESUME_SESSION_MAP")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| state_dir.join("resume_sessions.json")),
            },
            state_dir,
        }
    }
}

/// Runtime state (the approval store, plugin manifests, resume maps) lives in
/// `<HSMII_HOME>/runtime`, else `~/.hsmii/runtime`. It was the relative path
/// `.hsmii/runtime`, which resolved against the process working directory: the
/// same directory the worker uses as its default workspace root and the host
/// sandbox grants read/write, so an agent could write its own approval rules.
/// The relative path remains only when neither home is an absolute path.
fn default_state_dir(hsmii_home: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    hsmii_home
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|path| path.join(".hsmii"))
        })
        .unwrap_or_else(|| PathBuf::from(".hsmii"))
        .join("runtime")
}

#[cfg(test)]
mod tests {
    use super::default_state_dir;
    use std::path::PathBuf;

    #[test]
    fn state_dir_follows_hsmii_home() {
        assert_eq!(
            default_state_dir(
                Some(PathBuf::from("/srv/hsmii")),
                Some(PathBuf::from("/home/operator"))
            ),
            PathBuf::from("/srv/hsmii/runtime"),
            "HSMII_HOME must own the runtime state"
        );
    }

    #[test]
    fn state_dir_defaults_under_home_not_the_working_directory() {
        let state_dir = default_state_dir(None, Some(PathBuf::from("/home/operator")));
        assert_eq!(
            state_dir,
            PathBuf::from("/home/operator/.hsmii/runtime"),
            "without HSMII_HOME the approval store must live under the home directory, \
             not relative to whatever directory the process was started from"
        );
    }
}
