//! Expand `@/path/to/file` tokens (Cursor-style) into inlined markdown for prompts.

use anyhow::{anyhow, Result};
use regex::Regex;
use std::path::{Path, PathBuf};

const MAX_ATTACH_BYTES: usize = 64 * 1024;

fn looks_like_path_token(token: &str) -> bool {
    let t = token.trim();
    if t.is_empty() || t.len() > 2048 {
        return false;
    }
    if t.contains('@') && !t.starts_with('/') && !t.starts_with("./") && !t.starts_with("~/") {
        return false;
    }
    t.starts_with('/')
        || t.starts_with("./")
        || t.starts_with("../")
        || t.starts_with("~/")
        || t.contains('/')
        || t.ends_with(".md")
        || t.ends_with(".txt")
        || t.ends_with(".yaml")
        || t.ends_with(".yml")
        || t.ends_with(".eml")
}

fn resolve_against(token: &str, base: &Path) -> PathBuf {
    let t = token.trim();
    if let Some(rest) = t.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    let p = Path::new(t);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn resolve_attachment_path(token: &str, base: &Path) -> Result<Option<PathBuf>> {
    let path = resolve_against(token, base);
    if !path.is_file() {
        return Ok(None);
    }
    let base = base
        .canonicalize()
        .map_err(|e| anyhow!("canonicalize attachment base {}: {e}", base.display()))?;
    let path = path
        .canonicalize()
        .map_err(|e| anyhow!("canonicalize attachment path {}: {e}", path.display()))?;
    if !path.starts_with(&base) {
        return Ok(None);
    }
    Ok(Some(path))
}

/// Replace each `@token` with an inlined `## Attached: …` block when the path exists and is a file.
pub async fn expand_at_paths(text: &str, base_dir: &Path) -> Result<String> {
    let re = Regex::new(r"@([^\s\n]+)").expect("regex");
    let mut out = text.to_string();
    let mut replacements: Vec<(String, String)> = Vec::new();

    for cap in re.captures_iter(text) {
        let full = cap.get(0).map(|m| m.as_str()).unwrap_or("");
        let token = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if !looks_like_path_token(token) {
            continue;
        }
        let Some(path) = resolve_attachment_path(token, base_dir)? else {
            continue;
        };
        let bytes = tokio::fs::read(&path).await?;
        let slice = if bytes.len() > MAX_ATTACH_BYTES {
            let mut n = MAX_ATTACH_BYTES;
            while n > 0 && std::str::from_utf8(&bytes[..n]).is_err() {
                n -= 1;
            }
            &bytes[..n]
        } else {
            &bytes[..]
        };
        let body = String::from_utf8_lossy(slice);
        let note = if bytes.len() > MAX_ATTACH_BYTES {
            "\n\n_(truncated to 64 KiB)_"
        } else {
            ""
        };
        let block = format!(
            "\n\n## Attached file: `{}`\n\n{}{}\n",
            path.display(),
            body,
            note
        );
        replacements.push((full.to_string(), block));
    }

    for (needle, block) in replacements {
        out = out.replace(&needle, &block);
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn expands_file_inside_base() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.md");
        tokio::fs::write(&file, "hello").await.unwrap();

        let out = expand_at_paths("read @note.md", dir.path()).await.unwrap();

        assert!(out.contains("Attached file"));
        assert!(out.contains("hello"));
    }

    #[tokio::test]
    async fn skips_file_outside_base() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        tokio::fs::write(outside.path(), "secret").await.unwrap();
        let prompt = format!("read @{}", outside.path().display());

        let out = expand_at_paths(&prompt, base.path()).await.unwrap();

        assert_eq!(out, prompt);
    }
}
