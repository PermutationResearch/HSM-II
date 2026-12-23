//! Turns raw LSP results into evidence: workspace-relative paths, 0-based
//! ranges, and short line excerpts. Anything that does not resolve inside the
//! workspace root is dropped and counted, never reported.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::session::MAX_DOCUMENT_BYTES;
use crate::LspBridgeError;

/// Most locations returned for one references or definition call.
pub const MAX_LOCATIONS: usize = 1000;
/// Most text edits returned for one rename preview.
pub const MAX_RENAME_EDITS: usize = 5000;
/// Longest line excerpt, in characters.
pub const MAX_EXCERPT_CHARS: usize = 200;
const MAX_EXCERPT_FILES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationEvidence {
    /// Workspace-relative path with `/` separators.
    pub path: String,
    pub range: Range,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationSet {
    pub locations: Vec<LocationEvidence>,
    /// Locations the server returned that resolve outside the workspace root
    /// or are not `file:` URIs.
    pub filtered_outside_workspace: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEditEvidence {
    pub range: Range,
    pub new_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEditEvidence {
    pub path: String,
    pub edits: Vec<TextEditEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceOperationEvidence {
    /// `create`, `rename`, or `delete`.
    pub kind: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_path: Option<String>,
}

/// The `WorkspaceEdit` a rename would make. Never applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenamePreview {
    pub new_name: String,
    pub files: Vec<FileEditEvidence>,
    pub resource_operations: Vec<ResourceOperationEvidence>,
    pub edit_count: usize,
    /// Edits or resource operations that touch paths outside the workspace
    /// root. They are left out of `files`, so the preview is incomplete.
    pub filtered_outside_workspace: usize,
    /// True when nothing was filtered or truncated.
    pub complete: bool,
    pub truncated: bool,
    /// Always false: the bridge only previews.
    pub applied: bool,
}

#[derive(Deserialize)]
struct RawLocation {
    uri: String,
    range: Range,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLocationLink {
    target_uri: String,
    target_selection_range: Range,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawLocations {
    One(RawLocation),
    Many(Vec<RawLocation>),
    Links(Vec<RawLocationLink>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWorkspaceEdit {
    #[serde(default)]
    changes: Option<BTreeMap<String, Vec<RawTextEdit>>>,
    #[serde(default)]
    document_changes: Option<Vec<RawDocumentChange>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTextEdit {
    range: Range,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawDocumentChange {
    Edit(RawTextDocumentEdit),
    Resource(RawResourceOperation),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTextDocumentEdit {
    text_document: RawDocumentId,
    edits: Vec<RawTextEdit>,
}

#[derive(Deserialize)]
struct RawDocumentId {
    uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawResourceOperation {
    kind: String,
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    old_uri: Option<String>,
    #[serde(default)]
    new_uri: Option<String>,
}

fn malformed(method: &str, detail: impl std::fmt::Display) -> LspBridgeError {
    LspBridgeError::MalformedResult {
        method: method.to_string(),
        detail: detail.to_string(),
    }
}

/// Maps a references or definition result (`Location`, `Location[]`,
/// `LocationLink[]`, or null) to workspace evidence.
pub(crate) fn location_set(
    root: &Path,
    method: &str,
    result: Value,
) -> Result<LocationSet, LspBridgeError> {
    let raw: Vec<(String, Range)> = if result.is_null() {
        Vec::new()
    } else {
        match serde_json::from_value::<RawLocations>(result)
            .map_err(|err| malformed(method, err))?
        {
            RawLocations::One(location) => vec![(location.uri, location.range)],
            RawLocations::Many(locations) => locations
                .into_iter()
                .map(|location| (location.uri, location.range))
                .collect(),
            RawLocations::Links(links) => links
                .into_iter()
                .map(|link| (link.target_uri, link.target_selection_range))
                .collect(),
        }
    };

    let mut excerpts = ExcerptCache::default();
    let mut set = LocationSet {
        locations: Vec::new(),
        filtered_outside_workspace: 0,
        truncated: false,
    };
    for (uri, range) in raw {
        let Some((path, relative)) = workspace_path(root, &uri) else {
            set.filtered_outside_workspace += 1;
            continue;
        };
        if set.locations.len() == MAX_LOCATIONS {
            set.truncated = true;
            break;
        }
        set.locations.push(LocationEvidence {
            path: relative,
            range,
            excerpt: excerpts.line(&path, range.start.line),
        });
    }
    Ok(set)
}

/// Maps a rename result (`WorkspaceEdit` or null) to a preview.
pub(crate) fn rename_preview(
    root: &Path,
    method: &str,
    new_name: &str,
    result: Value,
) -> Result<RenamePreview, LspBridgeError> {
    let mut preview = RenamePreview {
        new_name: new_name.to_string(),
        files: Vec::new(),
        resource_operations: Vec::new(),
        edit_count: 0,
        filtered_outside_workspace: 0,
        complete: true,
        truncated: false,
        applied: false,
    };
    if result.is_null() {
        return Ok(preview);
    }
    let edit =
        serde_json::from_value::<RawWorkspaceEdit>(result).map_err(|err| malformed(method, err))?;

    let mut text_edits: Vec<(String, Vec<RawTextEdit>)> = Vec::new();
    let mut resources: Vec<RawResourceOperation> = Vec::new();
    // documentChanges supersedes changes when a server sends both.
    if let Some(changes) = edit.document_changes {
        for change in changes {
            match change {
                RawDocumentChange::Edit(document) => {
                    text_edits.push((document.text_document.uri, document.edits))
                }
                RawDocumentChange::Resource(operation) => resources.push(operation),
            }
        }
    } else if let Some(changes) = edit.changes {
        text_edits.extend(changes);
    }

    let mut excerpts = ExcerptCache::default();
    let mut files: Vec<FileEditEvidence> = Vec::new();
    for (uri, edits) in text_edits {
        if preview.truncated {
            break;
        }
        let Some((path, relative)) = workspace_path(root, &uri) else {
            preview.filtered_outside_workspace += edits.len();
            continue;
        };
        let mut evidence = Vec::with_capacity(edits.len());
        for edit in edits {
            if preview.edit_count == MAX_RENAME_EDITS {
                preview.truncated = true;
                break;
            }
            preview.edit_count += 1;
            evidence.push(TextEditEvidence {
                range: edit.range,
                new_text: edit.new_text,
                excerpt: excerpts.line(&path, edit.range.start.line),
            });
        }
        match files.iter_mut().find(|file| file.path == relative) {
            Some(file) => file.edits.extend(evidence),
            None => files.push(FileEditEvidence {
                path: relative,
                edits: evidence,
            }),
        }
    }

    for operation in resources {
        let (source, target) = match operation.kind.as_str() {
            "create" | "delete" => (operation.uri, None),
            "rename" => (operation.old_uri, operation.new_uri),
            other => {
                return Err(malformed(
                    method,
                    format!("unknown resource operation `{other}`"),
                ))
            }
        };
        let source = source.ok_or_else(|| malformed(method, "resource operation without a uri"))?;
        let Some((_, path)) = workspace_path(root, &source) else {
            preview.filtered_outside_workspace += 1;
            continue;
        };
        let new_path = match target {
            Some(target) => match workspace_path(root, &target) {
                Some((_, relative)) => Some(relative),
                None => {
                    preview.filtered_outside_workspace += 1;
                    continue;
                }
            },
            None if operation.kind == "rename" => {
                return Err(malformed(method, "rename operation without a newUri"))
            }
            None => None,
        };
        preview.resource_operations.push(ResourceOperationEvidence {
            kind: operation.kind,
            path,
            new_path,
        });
    }

    preview.files = files;
    preview.complete = preview.filtered_outside_workspace == 0 && !preview.truncated;
    Ok(preview)
}

/// Resolves a `file:` URI to its canonical path and its `/`-separated path
/// relative to `root`, or None when it is not a file URI or lies outside.
/// Paths that do not exist yet (a rename target) resolve through their
/// parent directory.
fn workspace_path(root: &Path, uri: &str) -> Option<(PathBuf, String)> {
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let path = url.to_file_path().ok()?;
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(_) => path.parent()?.canonicalize().ok()?.join(path.file_name()?),
    };
    let relative = canonical.strip_prefix(root).ok()?;
    let parts: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    let relative = if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    };
    Some((canonical, relative))
}

#[derive(Default)]
struct ExcerptCache {
    files: HashMap<PathBuf, Option<Vec<String>>>,
}

impl ExcerptCache {
    fn line(&mut self, path: &Path, line: u32) -> Option<String> {
        if !self.files.contains_key(path) {
            if self.files.len() >= MAX_EXCERPT_FILES {
                return None;
            }
            self.files.insert(path.to_path_buf(), read_lines(path));
        }
        let text = self.files.get(path)?.as_ref()?.get(line as usize)?.trim();
        Some(if text.chars().count() > MAX_EXCERPT_CHARS {
            let mut clipped: String = text.chars().take(MAX_EXCERPT_CHARS).collect();
            clipped.push('…');
            clipped
        } else {
            text.to_string()
        })
    }
}

fn read_lines(path: &Path) -> Option<Vec<String>> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_DOCUMENT_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.lines().map(str::to_string).collect())
}
