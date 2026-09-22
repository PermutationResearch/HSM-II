//! Transport-neutral workspace operation vocabulary.
//!
//! This module contains only the declarative operation shape shared by CLI,
//! MCP, UI, Code Mode, and executable plans. Runtime authority, leases,
//! publication, and receipts remain host-owned.

use serde::{Deserialize, Serialize};

const MAX_WORKSPACE_PATH_BYTES: usize = 4_096;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceEffectOperation {
    Read {
        path: String,
    },
    Stat {
        path: String,
    },
    Write {
        path: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_file_digest: Option<String>,
    },
    Patch {
        path: String,
        old_string: String,
        new_string: String,
        expected_file_digest: String,
    },
    Rename {
        from_path: String,
        to_path: String,
        expected_source_file_digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_destination_file_digest: Option<String>,
    },
    Delete {
        path: String,
        expected_file_digest: String,
    },
    Mkdir {
        path: String,
    },
    SetMetadata {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_file_digest: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unix_mode: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEffectKind {
    Read,
    Stat,
    Write,
    Patch,
    Rename,
    Delete,
    Mkdir,
    SetMetadata,
}

impl WorkspaceEffectKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Stat => "stat",
            Self::Write => "write",
            Self::Patch => "patch",
            Self::Rename => "rename",
            Self::Delete => "delete",
            Self::Mkdir => "mkdir",
            Self::SetMetadata => "set_metadata",
        }
    }
}

impl WorkspaceEffectOperation {
    #[must_use]
    pub const fn kind(&self) -> WorkspaceEffectKind {
        match self {
            Self::Read { .. } => WorkspaceEffectKind::Read,
            Self::Stat { .. } => WorkspaceEffectKind::Stat,
            Self::Write { .. } => WorkspaceEffectKind::Write,
            Self::Patch { .. } => WorkspaceEffectKind::Patch,
            Self::Rename { .. } => WorkspaceEffectKind::Rename,
            Self::Delete { .. } => WorkspaceEffectKind::Delete,
            Self::Mkdir { .. } => WorkspaceEffectKind::Mkdir,
            Self::SetMetadata { .. } => WorkspaceEffectKind::SetMetadata,
        }
    }

    /// Complete deterministic set of persistent paths this operation may
    /// mutate. Read-only operations deliberately return an empty set.
    #[must_use]
    pub fn declared_write_set(&self) -> Vec<String> {
        let mut paths = match self {
            Self::Read { .. } | Self::Stat { .. } => Vec::new(),
            Self::Write { path, .. }
            | Self::Patch { path, .. }
            | Self::Delete { path, .. }
            | Self::Mkdir { path }
            | Self::SetMetadata { path, .. } => vec![path.clone()],
            Self::Rename {
                from_path, to_path, ..
            } => vec![from_path.clone(), to_path.clone()],
        };
        paths.sort();
        paths.dedup();
        paths
    }

    pub fn validate(&self) -> Result<(), String> {
        let require_digest = |field: &str, digest: &str| {
            if digest.trim().is_empty() {
                Err(format!("{field} must be a non-empty file digest"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::Read { path } | Self::Stat { path } | Self::Mkdir { path } => {
                validate_workspace_path(path)
            }
            Self::Write {
                path,
                expected_file_digest,
                ..
            } => {
                validate_workspace_path(path)?;
                if let Some(digest) = expected_file_digest {
                    require_digest("expected_file_digest", digest)?;
                }
                Ok(())
            }
            Self::Patch {
                path,
                old_string,
                expected_file_digest,
                ..
            } => {
                validate_workspace_path(path)?;
                if old_string.is_empty() {
                    return Err("patch old_string must be non-empty".into());
                }
                require_digest("expected_file_digest", expected_file_digest)
            }
            Self::Rename {
                from_path,
                to_path,
                expected_source_file_digest,
                expected_destination_file_digest,
            } => {
                validate_workspace_path(from_path)?;
                validate_workspace_path(to_path)?;
                if from_path == to_path {
                    return Err("rename source and destination must differ".into());
                }
                require_digest("expected_source_file_digest", expected_source_file_digest)?;
                if let Some(digest) = expected_destination_file_digest {
                    require_digest("expected_destination_file_digest", digest)?;
                }
                Ok(())
            }
            Self::Delete {
                path,
                expected_file_digest,
            } => {
                validate_workspace_path(path)?;
                require_digest("expected_file_digest", expected_file_digest)
            }
            Self::SetMetadata {
                path,
                expected_file_digest,
                unix_mode,
            } => {
                validate_workspace_path(path)?;
                let digest = expected_file_digest.as_deref().ok_or_else(|| {
                    "set_metadata expected_file_digest is required for a regular file".to_owned()
                })?;
                require_digest("expected_file_digest", digest)?;
                let Some(unix_mode) = unix_mode else {
                    return Err("set_metadata unix_mode is required".into());
                };
                if *unix_mode > 0o7777 {
                    return Err("unix_mode must fit within 0o7777".into());
                }
                Ok(())
            }
        }
    }
}

/// Portable slash-separated workspace path. This is intentionally stricter
/// than any one host filesystem so a plan has the same meaning everywhere.
pub fn validate_workspace_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > MAX_WORKSPACE_PATH_BYTES
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
        || path
            .split('/')
            .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
    {
        return Err(format!("invalid portable workspace path {path:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_declares_both_paths_in_canonical_order() {
        let operation = WorkspaceEffectOperation::Rename {
            from_path: "z.txt".into(),
            to_path: "a.txt".into(),
            expected_source_file_digest: "sha256:source".into(),
            expected_destination_file_digest: None,
        };
        operation.validate().unwrap();
        assert_eq!(operation.declared_write_set(), ["a.txt", "z.txt"]);
    }

    #[test]
    fn paths_are_portable_and_relative() {
        for path in ["../secret", "/tmp/file", "C:/file", "a\\b", "a//b"] {
            assert!(validate_workspace_path(path).is_err(), "accepted {path:?}");
        }
        validate_workspace_path("src/lib.rs").unwrap();
    }

    #[test]
    fn metadata_operation_must_name_a_real_change() {
        let operation = WorkspaceEffectOperation::SetMetadata {
            path: "script.sh".into(),
            expected_file_digest: None,
            unix_mode: None,
        };
        assert!(operation.validate().is_err());
    }

    #[test]
    fn metadata_change_requires_a_regular_file_revision_fence() {
        let operation = WorkspaceEffectOperation::SetMetadata {
            path: "script.sh".into(),
            expected_file_digest: None,
            unix_mode: Some(0o755),
        };
        let error = operation
            .validate()
            .expect_err("unfenced metadata mutation must be rejected");
        assert!(error.contains("expected_file_digest"));
    }
}
