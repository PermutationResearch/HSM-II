//! Brings one checkout's index up to date.

use crate::chunk::chunks;
use crate::embed::{pack, Embedder};
use crate::merkle::{read_text, FileNode, Tree};
use crate::sha256_hex;
use crate::store::{self, Location, Namespace, Store};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const EMBED_BATCH: usize = 32;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct SyncReport {
    pub files: usize,
    pub updated: usize,
    pub removed: usize,
}

/// Re-indexes what changed since the last sync. `root` must be canonical.
pub fn sync(store: &mut Store, root: &Path) -> Result<(Namespace, SyncReport)> {
    let tx = store.write()?;
    let namespace = store::ensure_namespace(&tx, root)?;
    let before = store::load_tree(&tx, namespace)?;
    let after = Tree::scan(root, &before)?;
    let changes = before.changes_to(&after);
    let mut report = SyncReport {
        files: after.files.len(),
        ..SyncReport::default()
    };
    for path in &changes.removed {
        store::remove_file(&tx, namespace, path)?;
        report.removed += 1;
    }
    for path in &changes.upserted {
        // The file can change or vanish between the scan and this read. Index
        // what is read now; the older stat makes the next sync look again.
        let Some(text) = read_text(&root.join(path))? else {
            store::remove_file(&tx, namespace, path)?;
            continue;
        };
        let node = FileNode {
            hash: sha256_hex(text.as_bytes()),
            stat: after.files[path].stat,
        };
        store::insert_file(&tx, namespace, path, &node, &text, &chunks(path, &text))?;
        report.updated += 1;
    }
    for (path, node) in &after.files {
        if let Some(known) = before.files.get(path) {
            if known.hash == node.hash && known.stat != node.stat {
                store::refresh_stat(&tx, namespace, path, &node.stat)?;
            }
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    tx.execute(
        "UPDATE namespaces SET root_hash = ?2, synced_at = ?3 WHERE id = ?1",
        rusqlite::params![namespace.0, after.root_hash(), now],
    )?;
    tx.commit()?;
    Ok((namespace, report))
}

/// Reads a chunk from disk, or `None` when those lines no longer hold it.
pub fn read_chunk(root: &Path, at: &Location) -> Result<Option<String>> {
    let Some(text) = read_text(&root.join(&at.path))? else {
        return Ok(None);
    };
    Ok(slice(&text, at))
}

fn slice(text: &str, at: &Location) -> Option<String> {
    let lines: Vec<&str> = text
        .lines()
        .skip(at.start_line.checked_sub(1)?)
        .take((at.end_line + 1).checked_sub(at.start_line)?)
        .collect();
    let chunk = lines.join("\n");
    (sha256_hex(chunk.as_bytes()) == at.hash).then_some(chunk)
}

/// Embeds up to `limit` chunks that have no vector, saving after each batch.
/// Returns how many were embedded.
pub fn embed_missing(
    store: &mut Store,
    namespace: Namespace,
    root: &Path,
    embedder: &dyn Embedder,
    limit: usize,
    mut progress: impl FnMut(usize, usize),
) -> Result<usize> {
    let space = embedder.space();
    let missing = store.missing_vectors(namespace, &space, limit)?;
    let mut by_file: BTreeMap<&str, Vec<&Location>> = BTreeMap::new();
    for at in &missing {
        by_file.entry(&at.path).or_default().push(at);
    }
    let mut pending: Vec<(String, String)> = Vec::new();
    for (path, places) in by_file {
        if let Some(text) = read_text(&root.join(path))? {
            pending.extend(
                places
                    .into_iter()
                    .filter_map(|at| Some((at.hash.clone(), slice(&text, at)?))),
            );
        }
    }
    let mut done = 0;
    for batch in pending.chunks(EMBED_BATCH) {
        let texts: Vec<String> = batch.iter().map(|(_, text)| text.clone()).collect();
        let vectors = embedder.embed(&texts).context("embed chunks")?;
        let packed = batch
            .iter()
            .zip(&vectors)
            .map(|((hash, _), vector)| Ok((hash.clone(), pack(vector)?)))
            .collect::<Result<Vec<_>>>()?;
        store.put_vectors(&space, &packed)?;
        done += batch.len();
        progress(done, pending.len());
    }
    Ok(done)
}
