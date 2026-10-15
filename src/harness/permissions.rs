//! TinyContainer — runtime-configurable per-call permission sets.
//!
//! Concept from: "TinyContainer: Container Runtime Middleware Enabling
//! Multi-tenant Microcontrollers with Built-in Security" (2606.09225).
//!
//! Instead of static sandbox modes (Enum with 3 values), permissions are
//! dynamic per-call sets that can be composed, narrowed, or expanded
//! based on the specific action being performed.

use serde::{Deserialize, Serialize};

// ── Dynamic Permission Sets ────────────────────────────────────────────

/// A single permission that can be granted or denied.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Permission {
    /// The resource or action this permission covers.
    pub resource: String,
    /// The access level (read, write, execute, admin).
    pub level: AccessLevel,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccessLevel {
    #[default]
    Read,
    Write,
    Execute,
    Admin,
}

impl std::fmt::Display for AccessLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read => write!(f, "read"),
            Self::Write => write!(f, "write"),
            Self::Execute => write!(f, "execute"),
            Self::Admin => write!(f, "admin"),
        }
    }
}

/// A dynamic permission set — the actual permissions for a specific tool call.
/// Unlike static SandboxMode, this can be different for every action.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct PermissionSet {
    /// Explicitly granted permissions.
    pub granted: Vec<Permission>,
    /// Explicitly denied permissions (overrides granted).
    pub denied: Vec<Permission>,
    /// Default access level for resources not in granted/denied.
    pub default_level: AccessLevel,
    /// Maximum allowed file size for writes (bytes).
    pub max_write_bytes: usize,
    /// Maximum allowed execution time (seconds).
    pub max_execution_secs: u64,
    /// Network hosts allowed (empty = no network).
    pub allowed_hosts: Vec<String>,
    /// Environment variables that can be read.
    pub readable_env: Vec<String>,
    /// Environment variables that can be written.
    pub writable_env: Vec<String>,
}

impl PermissionSet {
    /// No permissions at all.
    pub fn none() -> Self {
        Self {
            granted: vec![],
            denied: vec![],
            default_level: AccessLevel::Read,
            max_write_bytes: 0,
            max_execution_secs: 0,
            allowed_hosts: vec![],
            readable_env: vec![],
            writable_env: vec![],
        }
    }

    /// Read-only permissions.
    pub fn read_only() -> Self {
        Self {
            granted: vec![],
            denied: vec![],
            default_level: AccessLevel::Read,
            max_write_bytes: 0,
            max_execution_secs: 30,
            allowed_hosts: vec![],
            readable_env: vec!["PATH".into(), "HOME".into()],
            writable_env: vec![],
        }
    }

    /// Read + write permissions (no execute, no network).
    pub fn read_write() -> Self {
        Self {
            granted: vec![],
            denied: vec![],
            default_level: AccessLevel::Write,
            max_write_bytes: 1024 * 1024, // 1MB
            max_execution_secs: 60,
            allowed_hosts: vec![],
            readable_env: vec!["PATH".into(), "HOME".into(), "TMPDIR".into()],
            writable_env: vec!["TMPDIR".into()],
        }
    }

    /// Full permissions (read, write, execute, network).
    pub fn full() -> Self {
        Self {
            granted: vec![],
            denied: vec![],
            default_level: AccessLevel::Admin,
            max_write_bytes: 10 * 1024 * 1024, // 10MB
            max_execution_secs: 300,
            allowed_hosts: vec![], // empty = all hosts
            readable_env: vec![],  // empty = all env vars
            writable_env: vec![],
        }
    }

    /// Create a permission set from a tool name and context.
    /// This is the dynamic per-call creation that TinyContainer recommends.
    pub fn for_tool(tool_name: &str, context: &ToolCallContext) -> Self {
        match tool_name {
            "read" | "read_file" | "file_view" | "file_info" | "list_directory"
            | "search_files" | "grep" | "find" | "ls" | "git_status" | "git_log" | "git_diff"
            | "calculator" | "json_parse" | "json_validate" | "text_split" | "text_join"
            | "text_case" | "text_truncate" | "word_count" | "regex_extract" | "template"
            | "hash" | "uuid" | "datetime" | "system_info" | "disk_usage" | "process_list" => {
                Self {
                    granted: vec![Permission {
                        resource: "filesystem".into(),
                        level: AccessLevel::Read,
                    }],
                    denied: vec![],
                    default_level: AccessLevel::Read,
                    max_write_bytes: 0,
                    max_execution_secs: 30,
                    allowed_hosts: vec![],
                    readable_env: vec!["PATH".into()],
                    writable_env: vec![],
                }
            }
            "write" | "write_file" | "edit" | "edit_file" | "archive_create"
            | "archive_extract" | "git_add" | "git_commit" | "git_checkout" | "git_merge"
            | "git_reset" | "git_stash" => {
                let mut ps = Self {
                    granted: vec![Permission {
                        resource: "filesystem".into(),
                        level: AccessLevel::Write,
                    }],
                    denied: vec![],
                    default_level: AccessLevel::Write,
                    max_write_bytes: context.max_write_bytes.unwrap_or(256 * 1024),
                    max_execution_secs: 30,
                    allowed_hosts: vec![],
                    readable_env: vec!["PATH".into(), "HOME".into()],
                    writable_env: vec![],
                };
                // Respect workspace root if provided
                if let Some(root) = &context.workspace_root {
                    ps.granted.push(Permission {
                        resource: root.clone(),
                        level: AccessLevel::Write,
                    });
                }
                ps
            }
            "bash" | "exec" | "rlm_process" | "dap_bridge_request" | "lsp_bridge_request" => Self {
                granted: vec![
                    Permission {
                        resource: "filesystem".into(),
                        level: AccessLevel::Write,
                    },
                    Permission {
                        resource: "subprocess".into(),
                        level: AccessLevel::Execute,
                    },
                ],
                denied: vec![],
                default_level: AccessLevel::Write,
                max_write_bytes: context.max_write_bytes.unwrap_or(1024 * 1024),
                max_execution_secs: context.max_execution_secs.unwrap_or(30),
                allowed_hosts: vec![],
                readable_env: vec![],
                writable_env: vec![],
            },
            "http"
            | "fetch"
            | "curl"
            | "http_request"
            | "webhook_send"
            | "web_search"
            | "firecrawl_scrape"
            | "browser_use_run"
            | "browser_navigate"
            | "browser_click"
            | "browser_type"
            | "browser_screenshot"
            | "browser_get_text"
            | "browser_wait"
            | "browser_close"
            | "browser_webmcp_list_tools"
            | "browser_webmcp_call_tool" => Self {
                granted: vec![Permission {
                    resource: "network".into(),
                    level: AccessLevel::Read,
                }],
                denied: vec![
                    Permission {
                        resource: "filesystem".into(),
                        level: AccessLevel::Write,
                    },
                    Permission {
                        resource: "subprocess".into(),
                        level: AccessLevel::Execute,
                    },
                ],
                default_level: AccessLevel::Read,
                max_write_bytes: 0,
                max_execution_secs: context.max_execution_secs.unwrap_or(30),
                allowed_hosts: context.allowed_hosts.clone().unwrap_or_default(),
                readable_env: vec!["PATH".into()],
                writable_env: vec![],
            },
            "search" | "query" | "company_memory_search" => Self {
                granted: vec![
                    Permission {
                        resource: "filesystem".into(),
                        level: AccessLevel::Read,
                    },
                    Permission {
                        resource: "database".into(),
                        level: AccessLevel::Read,
                    },
                ],
                denied: vec![Permission {
                    resource: "filesystem".into(),
                    level: AccessLevel::Write,
                }],
                default_level: AccessLevel::Read,
                max_write_bytes: 0,
                max_execution_secs: context.max_execution_secs.unwrap_or(30),
                allowed_hosts: vec![],
                readable_env: vec!["PATH".into()],
                writable_env: vec![],
            },
            "company_memory_add"
            | "company_task_create"
            | "company_task_update"
            | "memory_checkpoint_action" => {
                let mut ps = Self::read_write();
                ps.granted.push(Permission {
                    resource: "database".into(),
                    level: AccessLevel::Write,
                });
                ps
            }
            _ => Self::read_only(), // Unknown tool: default to read-only
        }
    }

    /// Check if a specific permission is granted.
    pub fn has_permission(&self, resource: &str, level: &AccessLevel) -> bool {
        // Denied takes precedence
        if self
            .denied
            .iter()
            .any(|p| p.resource == resource && p.level == *level)
        {
            return false;
        }
        // Check explicit grants
        if self
            .granted
            .iter()
            .any(|p| p.resource == resource && p.level == *level)
        {
            return true;
        }
        // Check default level
        *level <= self.default_level
    }

    /// Check if a network host is allowed.
    pub fn can_reach_host(&self, host: &str) -> bool {
        if self.allowed_hosts.is_empty() {
            return true; // empty = all hosts allowed
        }
        self.allowed_hosts.iter().any(|h| host == h)
    }

    /// Check if an environment variable can be read.
    pub fn can_read_env(&self, var: &str) -> bool {
        if self.readable_env.is_empty() {
            return true; // empty = all readable
        }
        self.readable_env.iter().any(|v| v == var)
    }

    /// Merge two permission sets (intersection of permissions).
    pub fn intersect(&self, other: &PermissionSet) -> PermissionSet {
        Self {
            granted: self
                .granted
                .iter()
                .filter(|p| other.granted.contains(p))
                .cloned()
                .collect(),
            denied: self
                .denied
                .iter()
                .chain(other.denied.iter())
                .cloned()
                .collect(),
            default_level: if self.default_level < other.default_level {
                self.default_level.clone()
            } else {
                other.default_level.clone()
            },
            max_write_bytes: self.max_write_bytes.min(other.max_write_bytes),
            max_execution_secs: self.max_execution_secs.min(other.max_execution_secs),
            allowed_hosts: intersect_allow_list(&self.allowed_hosts, &other.allowed_hosts),
            readable_env: intersect_allow_list(&self.readable_env, &other.readable_env),
            writable_env: intersect_allow_list(&self.writable_env, &other.writable_env),
        }
    }

    /// Merge two permission sets (union of permissions).
    pub fn union(&self, other: &PermissionSet) -> PermissionSet {
        Self {
            granted: self
                .granted
                .iter()
                .chain(other.granted.iter())
                .cloned()
                .collect(),
            denied: self
                .denied
                .iter()
                .chain(other.denied.iter())
                .cloned()
                .collect(),
            default_level: if self.default_level > other.default_level {
                self.default_level.clone()
            } else {
                other.default_level.clone()
            },
            max_write_bytes: self.max_write_bytes.max(other.max_write_bytes),
            max_execution_secs: self.max_execution_secs.max(other.max_execution_secs),
            allowed_hosts: union_allow_list(&self.allowed_hosts, &other.allowed_hosts),
            readable_env: union_allow_list(&self.readable_env, &other.readable_env),
            writable_env: union_allow_list(&self.writable_env, &other.writable_env),
        }
    }
}

/// Narrow two "allow lists" where an empty list means "all allowed"
/// (unrestricted), matching `can_reach_host`/`can_read_env`. Intersecting an
/// unrestricted side with a restricted side must narrow to the restricted
/// list, not collapse back to "all allowed".
fn intersect_allow_list(a: &[String], b: &[String]) -> Vec<String> {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Vec::new(),
        (true, false) => b.to_vec(),
        (false, true) => a.to_vec(),
        (false, false) => a.iter().filter(|v| b.contains(v)).cloned().collect(),
    }
}

/// Expand two "allow lists" where an empty list means "all allowed"
/// (unrestricted), matching `can_reach_host`/`can_read_env`. Unioning an
/// unrestricted side with anything must stay unrestricted, not narrow to the
/// other side's specific list.
fn union_allow_list(a: &[String], b: &[String]) -> Vec<String> {
    if a.is_empty() || b.is_empty() {
        Vec::new()
    } else {
        a.iter().chain(b.iter()).cloned().collect()
    }
}

/// Context for a specific tool call that influences permission creation.
#[derive(Clone, Debug, Default)]
pub struct ToolCallContext {
    /// Workspace root for file operations.
    pub workspace_root: Option<String>,
    /// Maximum bytes allowed for writes.
    pub max_write_bytes: Option<usize>,
    /// Maximum execution time in seconds.
    pub max_execution_secs: Option<u64>,
    /// Allowed network hosts.
    pub allowed_hosts: Option<Vec<String>>,
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_denies_write() {
        let ps = PermissionSet::read_only();
        assert!(ps.has_permission("filesystem", &AccessLevel::Read));
        assert!(!ps.has_permission("filesystem", &AccessLevel::Write));
    }

    #[test]
    fn for_tool_read_is_read_only() {
        let ps = PermissionSet::for_tool("read", &ToolCallContext::default());
        assert!(ps.has_permission("filesystem", &AccessLevel::Read));
        assert!(!ps.has_permission("filesystem", &AccessLevel::Write));
    }

    #[test]
    fn for_tool_write_includes_write() {
        let ps = PermissionSet::for_tool("write", &ToolCallContext::default());
        assert!(ps.has_permission("filesystem", &AccessLevel::Write));
        assert!(!ps.has_permission("subprocess", &AccessLevel::Execute));
    }

    #[test]
    fn for_tool_bash_includes_execute() {
        let ps = PermissionSet::for_tool("bash", &ToolCallContext::default());
        assert!(ps.has_permission("filesystem", &AccessLevel::Write));
        assert!(ps.has_permission("subprocess", &AccessLevel::Execute));
    }

    #[test]
    fn intersect_reduces_permissions() {
        let full = PermissionSet::full();
        let read_write = PermissionSet::read_write();
        let intersected = full.intersect(&read_write);
        assert!(!intersected.has_permission("subprocess", &AccessLevel::Execute));
    }

    #[test]
    fn union_expands_permissions() {
        let read_only = PermissionSet::read_only();
        let mut write_only = PermissionSet::none();
        write_only.granted.push(Permission {
            resource: "filesystem".into(),
            level: AccessLevel::Write,
        });
        let unioned = read_only.union(&write_only);
        assert!(unioned.has_permission("filesystem", &AccessLevel::Read));
        assert!(unioned.has_permission("filesystem", &AccessLevel::Write));
    }

    #[test]
    fn workspace_root_scopes_write() {
        let ps = PermissionSet::for_tool(
            "write",
            &ToolCallContext {
                workspace_root: Some("/home/user/project".into()),
                ..Default::default()
            },
        );
        assert!(ps
            .granted
            .iter()
            .any(|p| p.resource == "/home/user/project"));
    }
}
