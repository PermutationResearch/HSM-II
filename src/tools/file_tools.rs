//! File Operation Tools
//!
//! Read, write, and edit files with safety limits.

use anyhow::Result;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use tracing::debug;

use super::{object_schema, Tool, ToolOutput};

/// Maximum file size to read (10MB)
const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// Default lines to read
const DEFAULT_READ_LINES: usize = 2000;
/// Maximum edit size
const MAX_EDIT_SIZE: usize = 100_000;

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "destination path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "destination path has no valid file name".to_string())?;
    let temp = parent.join(format!(
        ".{file_name}.hsm-write-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| {
        let mut staged = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|error| error.to_string())?;
        if let Ok(metadata) = fs::metadata(path) {
            fs::set_permissions(&temp, metadata.permissions())
                .map_err(|error| error.to_string())?;
        }
        staged.write_all(bytes).map_err(|error| error.to_string())?;
        staged.sync_all().map_err(|error| error.to_string())?;
        drop(staged);
        fs::rename(&temp, path).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

// ============================================================================
// Read Tool
// ============================================================================

pub struct ReadTool;

impl ReadTool {
    pub fn new() -> Self {
        Self
    }

    /// Read a line range via `sed` inside `srt` (same sandbox as bash/write).
    fn read_file_via_srt(path: &Path, offset: usize, limit: usize) -> Result<String, String> {
        let start = offset.max(1);
        let end = start.saturating_add(limit.saturating_sub(1)).max(start);
        let argv = vec![
            "sed".to_string(),
            "-n".to_string(),
            format!("{},{}p", start, end),
            path.to_string_lossy().into_owned(),
        ];
        let (stdout, stderr, code) = crate::harness::run_srt_argv_blocking(&argv, None)?;
        if code != 0 {
            return Err(format!("srt sed read failed (exit {code}): {stderr}"));
        }
        Ok(stdout)
    }

    fn read_file_internal(
        &self,
        path: &Path,
        offset: usize,
        limit: usize,
    ) -> Result<String, String> {
        let metadata =
            fs::metadata(path).map_err(|e| format!("Cannot read file metadata: {}", e))?;

        if metadata.len() > MAX_FILE_SIZE {
            return Err(format!(
                "File too large: {} bytes (max: {})",
                metadata.len(),
                MAX_FILE_SIZE
            ));
        }

        let content = fs::read_to_string(path).map_err(|e| format!("Cannot read file: {}", e))?;

        let lines: Vec<&str> = content.lines().collect();
        let total_lines = lines.len();

        let start_idx = if offset > 0 { offset - 1 } else { 0 }.min(total_lines);
        let end_idx = (start_idx + limit).min(total_lines);

        let selected_lines: Vec<&str> = lines[start_idx..end_idx].to_vec();
        let result = selected_lines.join("\n");

        if start_idx > 0 || end_idx < total_lines {
            Ok(format!(
                "{}\n\n[Lines {}-{} of {}]",
                result,
                start_idx + 1,
                end_idx,
                total_lines
            ))
        } else {
            Ok(result)
        }
    }

    fn receipted_output(path_str: &str, path: &Path, content: String) -> ToolOutput {
        match fs::read(path) {
            Ok(bytes) => {
                let digest = hsm_hashline::file_digest(&bytes);
                ToolOutput::success(format!("{content}\n\n[read_receipt file_digest={digest}]"))
                    .with_metadata(serde_json::json!({
                        "read_receipt": {
                            "schema": "company_os.file_read_receipt.v1",
                            "path": path_str,
                            "file_digest": digest,
                        }
                    }))
            }
            Err(error) => ToolOutput::error(format!("Cannot create read receipt: {error}")),
        }
    }
}

#[async_trait::async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        "Read file contents with optional offset and limit. Shows line numbers if truncated."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("path", "Path to the file to read", true),
            (
                "offset",
                "Line number to start from (1-indexed, default: 1)",
                false,
            ),
            (
                "limit",
                "Maximum number of lines to read (default: 2000)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path_str = params.get("path").and_then(|v| v.as_str()).unwrap_or("");

        if path_str.is_empty() {
            return ToolOutput::error("Path parameter is required");
        }

        let path = match crate::harness::resolve_tool_fs_path(path_str) {
            Ok(p) => p,
            Err(e) => return ToolOutput::error(e),
        };

        if !path.exists() {
            return ToolOutput::error(format!("File not found: {}", path_str));
        }

        let offset: usize = params.get("offset").and_then(|v| v.as_u64()).unwrap_or(1) as usize;

        let limit: usize = params
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_READ_LINES as u64) as usize;

        debug!(
            "Reading file: {} (offset: {}, limit: {})",
            path_str, offset, limit
        );

        if crate::harness::srt_sandbox_enabled() {
            if let Err(e) = crate::harness::check_srt_write_allowed(&path) {
                // Re-use write-root allowlist for reads under SRT (same roots as sandbox policy).
                return ToolOutput::error(e);
            }
            match Self::read_file_via_srt(&path, offset, limit) {
                Ok(content) => {
                    return Self::receipted_output(
                        path_str,
                        &path,
                        format!("{content}\n\n[read via srt sed; offset={offset} limit={limit}]"),
                    );
                }
                Err(e) => return ToolOutput::error(e),
            }
        }

        match self.read_file_internal(&path, offset, limit) {
            Ok(content) => Self::receipted_output(path_str, &path, content),
            Err(e) => ToolOutput::error(e),
        }
    }
}

impl Default for ReadTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Write Tool
// ============================================================================

pub struct WriteTool;

impl WriteTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        "Write content to a file. Creates parent directories if needed. Overwrites existing files."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("path", "Path to the file to write", true),
            ("content", "Content to write to the file", true),
            (
                "expected_file_digest",
                "Fresh read_receipt file_digest when overwriting an existing file",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path_str = params.get("path").and_then(|v| v.as_str()).unwrap_or("");

        let content = params.get("content").and_then(|v| v.as_str()).unwrap_or("");

        if path_str.is_empty() {
            return ToolOutput::error("Path parameter is required");
        }

        let path = match crate::harness::resolve_tool_fs_path(path_str) {
            Ok(p) => p,
            Err(e) => return ToolOutput::error(e),
        };

        if let Err(e) = crate::harness::check_srt_write_allowed(&path) {
            return ToolOutput::error(e);
        }

        // Create parent directories
        if let Some(parent) = path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                return ToolOutput::error(format!("Failed to create directories: {}", e));
            }
        }

        let existed = path.exists();

        debug!("Writing file: {} ({} bytes)", path_str, content.len());

        let write_res = if crate::harness::srt_sandbox_enabled() {
            crate::harness::commit_bytes_via_srt(&path, content.as_bytes())
        } else {
            atomic_write(&path, content.as_bytes())
        };

        match write_res {
            Ok(_) => {
                let action = if existed { "Updated" } else { "Created" };
                let via = if crate::harness::srt_sandbox_enabled() {
                    " (via srt cp)"
                } else {
                    ""
                };
                ToolOutput::success(format!("{} file: {}{}", action, path_str, via)).with_metadata(
                    serde_json::json!({
                        "path": path_str,
                        "bytes_written": content.len(),
                        "existed": existed,
                        "srt": crate::harness::srt_sandbox_enabled(),
                    }),
                )
            }
            Err(e) => ToolOutput::error(format!("Failed to write file: {}", e)),
        }
    }
}

impl Default for WriteTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Edit Tool
// ============================================================================

pub struct EditTool;

impl EditTool {
    pub fn new() -> Self {
        Self
    }

    fn edit_file_internal(
        &self,
        path: &Path,
        old_string: &str,
        new_string: &str,
    ) -> Result<String, String> {
        let content = fs::read_to_string(path).map_err(|e| format!("Cannot read file: {}", e))?;

        if content.len() > MAX_EDIT_SIZE {
            return Err(format!(
                "File too large for editing: {} bytes",
                content.len()
            ));
        }

        if !content.contains(old_string) {
            return Err(format!(
                "Old string not found in file: '{}'",
                old_string.chars().take(50).collect::<String>()
            ));
        }

        let new_content = content.replacen(old_string, new_string, 1);

        if crate::harness::srt_sandbox_enabled() {
            crate::harness::commit_bytes_via_srt(path, new_content.as_bytes())
                .map_err(|e| format!("Failed to write file (srt): {}", e))?;
        } else {
            atomic_write(path, new_content.as_bytes())
                .map_err(|e| format!("Failed to write file: {}", e))?;
        }

        Ok(format!(
            "Successfully edited file: {}{}",
            path.display(),
            if crate::harness::srt_sandbox_enabled() {
                " (via srt cp)"
            } else {
                ""
            }
        ))
    }
}

#[async_trait::async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "Edit a file by replacing exact text. The old_string must match exactly (including whitespace)."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("path", "Path to the file to edit", true),
            (
                "old_string",
                "Exact text to replace (including whitespace)",
                true,
            ),
            ("new_string", "New text to insert", true),
            (
                "expected_file_digest",
                "Fresh read_receipt file_digest for the file being edited",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path_str = params.get("path").and_then(|v| v.as_str()).unwrap_or("");

        let old_string = params
            .get("old_string")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let new_string = params
            .get("new_string")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if path_str.is_empty() {
            return ToolOutput::error("Path parameter is required");
        }

        let path = match crate::harness::resolve_tool_fs_path(path_str) {
            Ok(p) => p,
            Err(e) => return ToolOutput::error(e),
        };

        if !path.exists() {
            return ToolOutput::error(format!("File not found: {}", path_str));
        }

        if let Err(e) = crate::harness::check_srt_write_allowed(&path) {
            return ToolOutput::error(e);
        }

        if old_string.is_empty() {
            return ToolOutput::error("old_string parameter is required");
        }

        debug!(
            "Editing file: {} (replacing {} bytes with {} bytes)",
            path_str,
            old_string.len(),
            new_string.len()
        );

        match self.edit_file_internal(&path, old_string, new_string) {
            Ok(msg) => ToolOutput::success(msg),
            Err(e) => ToolOutput::error(e),
        }
    }
}

impl Default for EditTool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::atomic_write;

    #[test]
    fn harness_constitution_atomic_write_replaces_complete_file_without_staging_debris() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open-in-editor.txt");
        std::fs::write(&path, b"old complete contents").unwrap();

        atomic_write(&path, b"new complete contents").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new complete contents");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("open-in-editor.txt")]);
    }
}
