//! Canonical ranked, token-budgeted repository map.

use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::{Component, Path};
use walkdir::{DirEntry, WalkDir};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryMapRequest {
    pub query: String,
    pub token_budget: usize,
    pub max_depth: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryMapEntry {
    pub path: String,
    pub kind: String,
    pub score: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryMap {
    pub schema: String,
    pub query: String,
    pub token_budget: usize,
    pub estimated_tokens: usize,
    pub truncated: bool,
    pub entries: Vec<RepositoryMapEntry>,
}

pub fn build_repository_map(
    workspace_root: &Path,
    request: &RepositoryMapRequest,
) -> anyhow::Result<RepositoryMap> {
    anyhow::ensure!(
        request.token_budget >= 64,
        "repository-map token budget must be at least 64"
    );
    anyhow::ensure!(
        request.max_depth > 0,
        "repository-map depth must be positive"
    );

    let root = workspace_root.canonicalize()?;
    anyhow::ensure!(
        root.is_dir(),
        "repository-map workspace must be a directory"
    );
    let query_terms = query_terms(&request.query);
    let mut ranked = Vec::new();
    let walker = WalkDir::new(&root)
        .follow_links(false)
        .max_depth(request.max_depth.min(32))
        .into_iter()
        .filter_entry(include_entry);

    for item in walker {
        let item = item?;
        if item.depth() == 0 || item.file_type().is_symlink() {
            continue;
        }
        let relative = item.path().strip_prefix(&root)?;
        if relative
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            continue;
        }
        let path = relative.to_string_lossy().replace('\\', "/");
        let kind = if item.file_type().is_dir() {
            "directory"
        } else {
            "file"
        };
        ranked.push(RepositoryMapEntry {
            score: rank_path(&path, kind, &query_terms),
            path,
            kind: kind.to_string(),
        });
    }

    ranked.sort_by_key(|entry| (Reverse(entry.score), entry.path.clone()));
    let total = ranked.len();
    let mut map = RepositoryMap {
        schema: "hsm.repository_map.v1".to_string(),
        query: request.query.trim().to_string(),
        token_budget: request.token_budget,
        estimated_tokens: 0,
        truncated: total > 0,
        entries: Vec::new(),
    };
    settle_estimate(&mut map)?;
    anyhow::ensure!(
        map.estimated_tokens <= request.token_budget,
        "repository-map token budget is too small for the response envelope"
    );

    for entry in ranked {
        map.entries.push(entry);
        map.truncated = map.entries.len() < total;
        settle_estimate(&mut map)?;
        if map.estimated_tokens > request.token_budget {
            map.entries.pop();
            map.truncated = true;
            settle_estimate(&mut map)?;
            break;
        }
    }
    Ok(map)
}

fn include_entry(entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    if entry.file_type().is_symlink() {
        return false;
    }
    !matches!(
        entry.file_name().to_str(),
        Some(".git" | "node_modules" | "target" | "dist" | ".next" | ".turbo" | "__pycache__")
    )
}

fn query_terms(query: &str) -> BTreeSet<String> {
    query
        .split(|character: char| {
            !character.is_alphanumeric() && character != '_' && character != '-'
        })
        .filter(|term| !term.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn rank_path(path: &str, kind: &str, terms: &BTreeSet<String>) -> i64 {
    let lower = path.to_lowercase();
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    let components = lower
        .split(|character: char| {
            character == '/' || character == '.' || character == '_' || character == '-'
        })
        .collect::<BTreeSet<_>>();
    let mut score = if kind == "file" { 20 } else { 5 };
    for term in terms {
        if basename == term {
            score += 180;
        } else if components.contains(term.as_str()) {
            score += 120;
        } else if basename.contains(term) {
            score += 80;
        } else if lower.contains(term) {
            score += 40;
        }
    }
    if matches!(
        basename,
        "readme.md" | "cargo.toml" | "package.json" | "agents.md"
    ) {
        score += 15;
    }
    let depth = path.matches('/').count() as i64;
    score - depth.min(12)
}

fn settle_estimate(map: &mut RepositoryMap) -> anyhow::Result<()> {
    for _ in 0..4 {
        let bytes = serde_json::to_vec(map)?.len();
        let estimate = hsm_agent_context::approx_tokens(bytes);
        if map.estimated_tokens == estimate {
            break;
        }
        map.estimated_tokens = estimate;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn fixture() -> TempDir {
        let root = TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("src/company_os")).unwrap();
        fs::create_dir_all(root.path().join("docs")).unwrap();
        fs::create_dir_all(root.path().join("node_modules/noise")).unwrap();
        fs::write(root.path().join("src/company_os/repository_map.rs"), "map").unwrap();
        fs::write(root.path().join("src/company_os/python.rs"), "python").unwrap();
        fs::write(root.path().join("docs/architecture.md"), "architecture").unwrap();
        fs::write(root.path().join("README.md"), "readme").unwrap();
        fs::write(root.path().join("node_modules/noise/index.js"), "noise").unwrap();
        root
    }

    #[test]
    fn map_is_ranked_deterministic_and_within_the_hard_budget() {
        let root = fixture();
        let request = RepositoryMapRequest {
            query: "repository map".into(),
            token_budget: 96,
            max_depth: 4,
        };
        let first = build_repository_map(root.path(), &request).unwrap();
        let second = build_repository_map(root.path(), &request).unwrap();
        assert_eq!(first, second);
        assert!(first.estimated_tokens <= request.token_budget);
        assert_eq!(first.entries[0].path, "src/company_os/repository_map.rs");
        assert!(first
            .entries
            .iter()
            .all(|entry| !entry.path.contains("node_modules")));
    }

    #[cfg(unix)]
    #[test]
    fn map_never_follows_a_symlink_outside_the_workspace() {
        use std::os::unix::fs::symlink;
        let root = fixture();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        symlink(outside.path(), root.path().join("outside-link")).unwrap();
        let map = build_repository_map(
            root.path(),
            &RepositoryMapRequest {
                query: "secret".into(),
                token_budget: 128,
                max_depth: 5,
            },
        )
        .unwrap();
        assert!(map
            .entries
            .iter()
            .all(|entry| !entry.path.contains("secret")));
        assert!(map.entries.iter().all(|entry| entry.path != "outside-link"));
    }
}
