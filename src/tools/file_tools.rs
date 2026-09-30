//! File Operation Tools
//!
//! Read, write, and edit files with safety limits.

use anyhow::Result;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use tracing::debug;

use super::file_revision::{expected_revision, require_revision, PublicationGuard, RevisionError};
use super::{object_schema, Tool, ToolOutput};

async fn revision_refusal(error: RevisionError) -> ToolOutput {
    crate::company_os::pre_write_guardrails::record_active_revision_refusal(
        error.code,
        &error.message,
    )
    .await;
    ToolOutput::error(error.to_string()).with_metadata(serde_json::json!({
        "refusal": { "code": error.code, "file_publication_started": false }
    }))
}

/// Maximum file size to read (10MB)
const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// Default lines to read
const DEFAULT_READ_LINES: usize = 2000;
/// Maximum edit size
const MAX_EDIT_SIZE: usize = 100_000;

fn atomic_write(path: &Path, bytes: &[u8], create_only: bool) -> Result<(), String> {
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
        if create_only {
            fs::hard_link(&temp, path).map_err(|error| error.to_string())?;
            // Publication has succeeded; leftover staging cleanup is best effort.
            let _ = fs::remove_file(&temp);
        } else {
            fs::rename(&temp, path).map_err(|error| error.to_string())?;
        }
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

    /// Capture bounded bytes through SRT; text and digest use this one capture.
    fn read_file_via_srt(path: &Path) -> Result<Vec<u8>, String> {
        let _guard = PublicationGuard::acquire(path).map_err(|e| e.to_string())?;
        let argv = vec![
            "head".to_string(),
            "-c".to_string(),
            (MAX_FILE_SIZE + 1).to_string(),
            path.to_string_lossy().into_owned(),
        ];
        let (stdout, stderr, code) = crate::harness::run_srt_argv_bytes_blocking(&argv, None)?;
        if code != 0 {
            return Err(format!("srt file read failed (exit {code}): {stderr}"));
        }
        Ok(stdout)
    }

    fn render_capture(bytes: &[u8], offset: usize, limit: usize) -> Result<String, String> {
        if bytes.len() as u64 > MAX_FILE_SIZE {
            return Err(format!(
                "File too large: {} bytes (max: {})",
                bytes.len(),
                MAX_FILE_SIZE
            ));
        }
        let content =
            std::str::from_utf8(bytes).map_err(|e| format!("Cannot read UTF-8 file: {e}"))?;

        let lines: Vec<&str> = content.lines().collect();
        let total_lines = lines.len();

        let start_idx = if offset > 0 { offset - 1 } else { 0 }.min(total_lines);
        let end_idx = start_idx.saturating_add(limit).min(total_lines);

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

    fn receipted_output(path_str: &str, bytes: Vec<u8>, offset: usize, limit: usize) -> ToolOutput {
        match Self::render_capture(&bytes, offset, limit) {
            Ok(content) => {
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
            match Self::read_file_via_srt(&path) {
                Ok(bytes) => {
                    return Self::receipted_output(path_str, bytes, offset, limit);
                }
                Err(e) => return ToolOutput::error(e),
            }
        }

        let guard = match PublicationGuard::acquire(&path) {
            Ok(guard) => guard,
            Err(error) => return revision_refusal(error).await,
        };
        match guard.read(MAX_FILE_SIZE) {
            Ok(Some(bytes)) => Self::receipted_output(path_str, bytes, offset, limit),
            Ok(None) => ToolOutput::error("File no longer exists"),
            Err(error) => revision_refusal(error).await,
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
        "Write content to a file. Creates parent directories if needed. Existing files require expected_file_digest from a fresh read receipt."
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

        let expected = match expected_revision(&params) {
            Ok(expected) => expected,
            Err(error) => return revision_refusal(error).await,
        };

        // A retained revision never authorizes recreating a deleted directory.
        if expected.is_some() && !path.exists() {
            return revision_refusal(require_revision(None, expected).unwrap_err()).await;
        }
        // New-path writes may create parents, but a subsequent refusal does not
        // imply these preparatory directories were rolled back.
        if let Some(parent) = path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                return ToolOutput::error(format!("Failed to create directories: {}", e));
            }
        }

        let guard = match PublicationGuard::acquire(&path) {
            Ok(guard) => guard,
            Err(error) => return revision_refusal(error).await,
        };
        let current = match guard.read(MAX_FILE_SIZE) {
            Ok(current) => current,
            Err(error) => return revision_refusal(error).await,
        };
        if let Err(error) = require_revision(current.as_deref(), expected) {
            return revision_refusal(error).await;
        }
        let existed = current.is_some();
        let path = guard.path();

        debug!("Writing file: {} ({} bytes)", path_str, content.len());

        let write_res = if crate::harness::srt_sandbox_enabled() {
            if existed {
                crate::harness::commit_bytes_via_srt(path, content.as_bytes())
            } else {
                crate::harness::create_bytes_via_srt(path, content.as_bytes())
            }
        } else {
            atomic_write(path, content.as_bytes(), !existed)
        };

        match write_res {
            Ok(_) => {
                let action = if existed { "Updated" } else { "Created" };
                let via = if crate::harness::srt_sandbox_enabled() {
                    " (via srt cp)"
                } else {
                    ""
                };
                let old_file_digest = current.as_deref().map(hsm_hashline::file_digest);
                // Re-read through the held publication guard so the receipt describes
                // the bytes that actually landed, not the bytes this caller intended.
                // A failed re-read makes no digest claim instead of an unverified one.
                let new_file_digest = guard
                    .read(MAX_FILE_SIZE)
                    .ok()
                    .flatten()
                    .map(|published| hsm_hashline::file_digest(&published));
                ToolOutput::success(format!(
                    "{} file: {}{}{}",
                    action,
                    path_str,
                    via,
                    match &new_file_digest {
                        Some(digest) => format!("\n\n[write_receipt new_file_digest={digest}]"),
                        None => String::new(),
                    }
                ))
                .with_metadata(serde_json::json!({
                    "path": path_str,
                    "bytes_written": content.len(),
                    "existed": existed,
                    "srt": crate::harness::srt_sandbox_enabled(),
                    "write_receipt": {
                        "schema": "company_os.file_write_receipt.v1",
                        "path": path_str,
                        "old_file_digest": old_file_digest,
                        "new_file_digest": new_file_digest,
                        "digest_verified": new_file_digest.is_some(),
                    },
                }))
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

/// Digest evidence for one successful edit publication, returned to the caller
/// so that "the edit" and "the evidence row" are the same object.
struct EditPublication {
    message: String,
    old_file_digest: String,
    /// Digest of the bytes verified on disk after publication; `None` when the
    /// post-publication re-read did not confirm them.
    new_file_digest: Option<String>,
}

impl EditTool {
    pub fn new() -> Self {
        Self
    }

    fn edit_file_internal(
        &self,
        path: &Path,
        old_string: &str,
        new_string: &str,
        expected: Option<&str>,
    ) -> Result<EditPublication, String> {
        let guard = PublicationGuard::acquire(path).map_err(|e| e.to_string())?;
        let bytes = guard
            .read(MAX_EDIT_SIZE as u64)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "file_revision_conflict: file no longer exists".to_owned())?;
        let old_file_digest = hsm_hashline::file_digest(&bytes);
        require_revision(Some(&bytes), expected).map_err(|e| e.to_string())?;
        let content = String::from_utf8(bytes).map_err(|e| format!("Cannot read file: {e}"))?;
        let path = guard.path();

        if content.len() > MAX_EDIT_SIZE {
            return Err(format!(
                "File too large for editing: {} bytes",
                content.len()
            ));
        }

        let occurrences = count_occurrences(&content, old_string);
        if occurrences == 0 {
            return Err(format!(
                "Old string not found in file: '{}'",
                old_string.chars().take(50).collect::<String>()
            ));
        }
        // The digest proves the file is the one that was read; uniqueness
        // proves the edit lands where the model meant it to.
        if occurrences > 1 {
            return Err(format!(
                "old_string matches {occurrences} locations in the file; include enough \
                 surrounding text that it matches exactly one: '{}'",
                old_string.chars().take(50).collect::<String>()
            ));
        }

        let new_content = content.replacen(old_string, new_string, 1);

        if crate::harness::srt_sandbox_enabled() {
            crate::harness::commit_bytes_via_srt(path, new_content.as_bytes())
                .map_err(|e| format!("Failed to write file (srt): {}", e))?;
        } else {
            atomic_write(path, new_content.as_bytes(), false)
                .map_err(|e| format!("Failed to write file: {}", e))?;
        }

        let new_file_digest = guard
            .read(MAX_EDIT_SIZE as u64)
            .ok()
            .flatten()
            .map(|published| hsm_hashline::file_digest(&published));
        Ok(EditPublication {
            message: format!(
                "Successfully edited file: {}{}{}",
                path.display(),
                if crate::harness::srt_sandbox_enabled() {
                    " (via srt cp)"
                } else {
                    ""
                },
                match &new_file_digest {
                    Some(digest) => format!("\n\n[edit_receipt new_file_digest={digest}]"),
                    None => String::new(),
                }
            ),
            old_file_digest,
            new_file_digest,
        })
    }
}

/// Counts occurrences of `needle`, including overlapping ones, so that an
/// ambiguous target such as `aa` in `aaa` is not mistaken for a unique one.
fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut start = 0;
    while let Some(found) = haystack[start..].find(needle) {
        count += 1;
        let at = start + found;
        start = at + haystack[at..].chars().next().map_or(1, char::len_utf8);
        if start > haystack.len() {
            break;
        }
    }
    count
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
                true,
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

        if let Err(e) = crate::harness::check_srt_write_allowed(&path) {
            return ToolOutput::error(e);
        }

        if old_string.is_empty() {
            return ToolOutput::error("old_string parameter is required");
        }

        let expected = match expected_revision(&params) {
            Ok(expected) => expected,
            Err(error) => return revision_refusal(error).await,
        };

        debug!(
            "Editing file: {} (replacing {} bytes with {} bytes)",
            path_str,
            old_string.len(),
            new_string.len()
        );

        match self.edit_file_internal(&path, old_string, new_string, expected) {
            Ok(publication) => {
                let EditPublication {
                    message,
                    old_file_digest,
                    new_file_digest,
                } = publication;
                let digest_verified = new_file_digest.is_some();
                ToolOutput::success(message).with_metadata(serde_json::json!({
                    "path": path_str,
                    "edit_receipt": {
                        "schema": "company_os.file_edit_receipt.v1",
                        "path": path_str,
                        "old_file_digest": old_file_digest,
                        "new_file_digest": new_file_digest,
                        "digest_verified": digest_verified,
                    },
                }))
            }
            Err(e) => {
                let code = e.split(':').next().unwrap_or("").to_owned();
                if code.starts_with("file_revision_") {
                    crate::company_os::pre_write_guardrails::record_active_revision_refusal(
                        &code, &e,
                    )
                    .await;
                    ToolOutput::error(e).with_metadata(serde_json::json!({
                        "refusal": { "code": code, "file_publication_started": false }
                    }))
                } else {
                    ToolOutput::error(e)
                }
            }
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
    use super::{EditTool, ReadTool, Tool, WriteTool};
    use serde_json::json;

    #[tokio::test]
    async fn stale_edit_preserves_another_writers_update() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "shared instructions\n").unwrap();
        let read = ReadTool.execute(json!({"path": path})).await;
        assert!(read.success, "{read:?}");
        let digest = read.metadata.unwrap()["read_receipt"]["file_digest"].clone();
        std::fs::write(&path, "shared instructions\nreviewed addition\n").unwrap();
        let result = EditTool
            .execute(json!({
                "path": path, "old_string": "instructions", "new_string": "rules",
                "expected_file_digest": digest
            }))
            .await;
        assert!(!result.success, "stale edit was accepted: {result:?}");
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "shared instructions\nreviewed addition\n"
        );
    }

    #[tokio::test]
    async fn overwrite_without_revision_preserves_existing_document() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "approved instructions").unwrap();
        let result = WriteTool
            .execute(json!({"path": path, "content": "unreviewed"}))
            .await;
        assert!(
            !result.success,
            "unversioned overwrite was accepted: {result:?}"
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "approved instructions"
        );
    }

    #[tokio::test]
    async fn malformed_explicit_revision_cannot_fall_back_to_a_read_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "approved instructions").unwrap();
        let digest = hsm_hashline::file_digest(b"approved instructions");
        let result = WriteTool
            .execute(json!({
                "path": path,
                "content": "unreviewed",
                "expected_file_digest": 7,
                "read_receipt": { "file_digest": digest }
            }))
            .await;
        assert!(
            !result.success,
            "malformed explicit revision was ignored: {result:?}"
        );
        assert_eq!(
            result.metadata.unwrap()["refusal"]["code"],
            "file_revision_invalid"
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "approved instructions"
        );
    }

    #[tokio::test]
    async fn cooperating_publication_blocks_tools_until_guard_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "original").unwrap();
        let digest = hsm_hashline::file_digest(b"original");
        let guard = super::PublicationGuard::acquire(&path).unwrap();
        let params =
            json!({"path": path, "content": "replacement", "expected_file_digest": digest});
        let result = WriteTool.execute(params.clone()).await;
        assert!(
            !result.success,
            "write bypassed another publisher: {result:?}"
        );
        assert_eq!(
            result.metadata.unwrap()["refusal"]["code"],
            "file_revision_busy"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        drop(guard);
        let result = WriteTool.execute(params).await;
        assert!(result.success, "{result:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "replacement");
    }

    #[tokio::test]
    async fn matching_revision_permits_exact_edit_and_rejects_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "règle\r\n").unwrap();
        let read = ReadTool.execute(json!({"path": path})).await;
        assert!(read.success, "{read:?}");
        let params = json!({"path": path, "old_string": "règle", "new_string": "règle reviewed",
            "expected_file_digest": read.metadata.unwrap()["read_receipt"]["file_digest"]});
        let first = EditTool.execute(params.clone()).await;
        assert!(first.success, "{first:?}");
        let second = EditTool.execute(params).await;
        assert!(!second.success, "revision was reused: {second:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "règle reviewed\r\n");
    }

    #[tokio::test]
    async fn partial_read_receipt_identifies_exact_whole_file_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        let bytes = "\u{feff}first\r\nrègle\r\nlast\r\n".as_bytes();
        std::fs::write(&path, bytes).unwrap();
        let read = ReadTool
            .execute(json!({"path": path, "offset": 2, "limit": 1}))
            .await;
        assert!(read.success, "{read:?}");
        assert!(
            read.result.starts_with("règle\n\n[Lines 2-2 of 3]"),
            "{}",
            read.result
        );
        assert_eq!(
            read.metadata.unwrap()["read_receipt"]["file_digest"],
            hsm_hashline::file_digest(bytes)
        );
    }

    #[tokio::test]
    async fn ambiguous_old_string_is_refused_and_leaves_the_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "[a]\nenabled = false\n\n[b]\nenabled = false\n";
        std::fs::write(&path, original).unwrap();
        let read = ReadTool.execute(json!({"path": path})).await;
        assert!(read.success, "{read:?}");
        let digest = read.metadata.unwrap()["read_receipt"]["file_digest"].clone();

        let result = EditTool
            .execute(json!({
                "path": path,
                "old_string": "enabled = false",
                "new_string": "enabled = true",
                "expected_file_digest": digest,
            }))
            .await;
        assert!(
            !result.success,
            "an ambiguous edit must be refused: {result:?}"
        );
        assert!(
            result
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("2 locations"),
            "{result:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn occurrence_count_includes_overlapping_matches() {
        assert_eq!(super::count_occurrences("aaa", "aa"), 2);
        assert_eq!(super::count_occurrences("règle règle", "règle"), 2);
        assert_eq!(super::count_occurrences("abc", "d"), 0);
        assert_eq!(super::count_occurrences("abc", ""), 0);
    }

    #[tokio::test]
    async fn deleted_document_edit_returns_revision_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.md");
        let result = EditTool
            .execute(
                json!({"path": path, "old_string": "old", "new_string": "new",
            "expected_file_digest": hsm_hashline::file_digest(b"old")}),
            )
            .await;
        assert!(!result.success);
        assert_eq!(
            result.metadata.unwrap()["refusal"]["code"],
            "file_revision_conflict"
        );
        assert!(!path.exists());
    }

    #[test]
    fn new_file_publication_cannot_clobber_a_file_that_appeared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handbook.md");
        std::fs::write(&path, "other publisher").unwrap();
        assert!(atomic_write(&path, b"replacement", true).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "other publisher");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn new_document_needs_no_prior_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.md");
        let result = WriteTool
            .execute(json!({"path": path, "content": "draft"}))
            .await;
        assert!(result.success, "{result:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "draft");
    }

    #[tokio::test]
    async fn document_path_metacharacters_are_literal_through_read_write_and_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board notes '$literal'.md");
        let created = WriteTool
            .execute(json!({"path": path, "content": "draft"}))
            .await;
        assert!(created.success, "{created:?}");
        let read = ReadTool.execute(json!({"path": path})).await;
        assert!(read.success, "{read:?}");
        let edited = EditTool
            .execute(
                json!({"path": path, "old_string": "draft", "new_string": "reviewed",
            "expected_file_digest": read.metadata.unwrap()["read_receipt"]["file_digest"]}),
            )
            .await;
        assert!(edited.success, "{edited:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "reviewed");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn harness_constitution_atomic_write_replaces_complete_file_without_staging_debris() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open-in-editor.txt");
        std::fs::write(&path, b"old complete contents").unwrap();

        atomic_write(&path, b"new complete contents", false).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new complete contents");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("open-in-editor.txt")]);
    }

    /// A successful publication must describe what landed on disk, so that "the
    /// edit" and "the evidence" are one object instead of two things that agree by
    /// convention. The digest is re-read through the held publication guard, so it
    /// reports the published bytes rather than the bytes the caller intended.
    #[tokio::test]
    async fn write_and_edit_receipts_carry_verified_content_digests() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.md");

        let created = WriteTool
            .execute(json!({"path": path, "content": "first revision\n"}))
            .await;
        assert!(created.success, "{created:?}");
        let created_digest = hsm_hashline::file_digest(b"first revision\n");
        let created_receipt = created.metadata.unwrap()["write_receipt"].clone();
        assert_eq!(
            created_receipt["schema"],
            "company_os.file_write_receipt.v1"
        );
        assert_eq!(created_receipt["new_file_digest"], created_digest);
        assert_eq!(created_receipt["digest_verified"], true);
        assert_eq!(created_receipt["old_file_digest"], serde_json::Value::Null);

        let edited = EditTool
            .execute(json!({
                "path": path,
                "old_string": "first",
                "new_string": "second",
                "expected_file_digest": created_digest,
            }))
            .await;
        assert!(edited.success, "{edited:?}");
        let edited_receipt = edited.metadata.unwrap()["edit_receipt"].clone();
        assert_eq!(edited_receipt["schema"], "company_os.file_edit_receipt.v1");
        assert_eq!(edited_receipt["old_file_digest"], created_digest);
        assert_eq!(
            edited_receipt["new_file_digest"],
            hsm_hashline::file_digest(b"second revision\n")
        );
        assert_eq!(edited_receipt["digest_verified"], true);
    }
}
