//! Change detection: a tree of SHA-256 hashes over a checkout.

use crate::sha256_hex;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Files larger than this are generated or data, not code worth searching.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// What identifies a file as unchanged without reading it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stat {
    pub size: i64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
    pub inode: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileNode {
    pub hash: String,
    pub stat: Stat,
}

/// Files by path relative to the root, `/`-separated.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tree {
    pub files: BTreeMap<String, FileNode>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Changes {
    /// Added or edited paths.
    pub upserted: Vec<String>,
    pub removed: Vec<String>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.upserted.is_empty() && self.removed.is_empty()
    }
}

/// Names that usually hold credentials. They are never read.
fn is_secret(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let env = lower == ".env"
        || lower == ".envrc"
        || (lower.starts_with(".env.")
            && !matches!(
                lower.as_str(),
                ".env.example" | ".env.sample" | ".env.template"
            ));
    env || matches!(
        lower.as_str(),
        ".netrc" | ".npmrc" | ".pypirc" | ".pgpass" | "credentials.json" | "id_rsa" | "id_ed25519"
    ) || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// Reads an indexable text file, or `None` when it is binary, too large, not a
/// regular file, or looks like a secret.
pub fn read_text(path: &Path) -> Result<Option<String>> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if is_secret(name) {
        return Ok(None);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("stat {}", path.display())),
    };
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if bytes.contains(&0) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

impl Tree {
    /// Walks `root`, reusing hashes from `previous` for files whose stat is
    /// unchanged. Gitignore rules apply even outside a git repository.
    pub fn scan(root: &Path, previous: &Tree) -> Result<Tree> {
        let mut files = BTreeMap::new();
        let walk = ignore::WalkBuilder::new(root)
            .hidden(false)
            .require_git(false)
            .follow_links(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        for entry in walk {
            let entry = entry.context("walk checkout")?;
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(relative) = entry
                .path()
                .strip_prefix(root)
                .ok()
                .and_then(|path| path.to_str())
            else {
                continue;
            };
            // Stat before reading: an edit during the read then looks changed
            // on the next scan instead of being missed.
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            let stat = Stat {
                size: meta.size() as i64,
                mtime_ns: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
                ctime_ns: meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
                inode: meta.ino() as i64,
            };
            let known = previous.files.get(relative);
            if let Some(known) = known.filter(|known| known.stat == stat) {
                files.insert(relative.to_owned(), known.clone());
                continue;
            }
            if let Some(text) = read_text(entry.path())? {
                let hash = sha256_hex(text.as_bytes());
                files.insert(relative.to_owned(), FileNode { hash, stat });
            }
        }
        Ok(Tree { files })
    }

    /// Directory hashes by path; the root is `""`. A directory's hash covers
    /// the sorted names, kinds and hashes of its children.
    pub fn directory_hashes(&self) -> BTreeMap<String, String> {
        let mut children: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        children.entry(String::new()).or_default();
        for (path, node) in &self.files {
            let (dir, name) = split(path);
            children
                .entry(dir.to_owned())
                .or_default()
                .insert(format!("f {name}"), node.hash.clone());
            let mut dir = dir;
            while !dir.is_empty() {
                dir = split(dir).0;
                children.entry(dir.to_owned()).or_default();
            }
        }
        let mut dirs: Vec<String> = children.keys().cloned().collect();
        // Deepest first, so every child directory is hashed before its parent.
        dirs.sort_by_key(|dir| std::cmp::Reverse(depth(dir)));
        let mut hashes = BTreeMap::new();
        for dir in dirs {
            let mut material = String::new();
            for (name, hash) in &children[&dir] {
                material.push_str(&format!("{name}\0{hash}\n"));
            }
            let hash = sha256_hex(material.as_bytes());
            let (parent, name) = split(&dir);
            // The root comes last and has no parent.
            if let Some(siblings) = children.get_mut(parent).filter(|_| !dir.is_empty()) {
                siblings.insert(format!("d {name}"), hash.clone());
            }
            hashes.insert(dir, hash);
        }
        hashes
    }

    pub fn root_hash(&self) -> String {
        self.directory_hashes().remove("").unwrap_or_default()
    }

    /// What must be re-indexed to go from `self` to `next`.
    pub fn changes_to(&self, next: &Tree) -> Changes {
        let mut changes = Changes::default();
        for (path, node) in &next.files {
            if self.files.get(path).map(|known| &known.hash) != Some(&node.hash) {
                changes.upserted.push(path.clone());
            }
        }
        for path in self.files.keys() {
            if !next.files.contains_key(path) {
                changes.removed.push(path.clone());
            }
        }
        changes
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.matches('/').count() + 1
    }
}
