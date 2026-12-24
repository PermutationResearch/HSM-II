//! The SQLite file shared by every indexed checkout.

use crate::chunk::Chunk;
use crate::merkle::{FileNode, Stat, Tree};
use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS namespaces(
  id INTEGER PRIMARY KEY, root TEXT NOT NULL UNIQUE, root_hash TEXT NOT NULL DEFAULT '',
  synced_at INTEGER);
CREATE TABLE IF NOT EXISTS files(
  id INTEGER PRIMARY KEY, namespace INTEGER NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
  path TEXT NOT NULL, hash TEXT NOT NULL,
  size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, ctime_ns INTEGER NOT NULL, inode INTEGER NOT NULL,
  UNIQUE(namespace, path));
CREATE TABLE IF NOT EXISTS chunks(
  id INTEGER PRIMARY KEY, file INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  start_line INTEGER NOT NULL, end_line INTEGER NOT NULL, hash TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS chunks_file ON chunks(file);
CREATE INDEX IF NOT EXISTS chunks_hash ON chunks(hash);
CREATE TABLE IF NOT EXISTS vectors(
  model TEXT NOT NULL, hash TEXT NOT NULL, vector BLOB NOT NULL,
  PRIMARY KEY(model, hash)) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS words USING fts5(
  body, path, content='', contentless_delete=1);
CREATE VIRTUAL TABLE IF NOT EXISTS trigrams USING fts5(
  body, content='', contentless_delete=1, detail=none, tokenize='trigram');
";

pub struct Store {
    pub(crate) db: Connection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Namespace(pub(crate) i64);

/// Where one chunk lives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Location {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub hash: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Status {
    pub root: String,
    pub root_hash: String,
    pub synced_at_unix: Option<i64>,
    pub files: i64,
    pub chunks: i64,
    pub chunks_with_vectors: i64,
}

/// `$CODE_INDEX_DB`, else a file in the user's state directory.
pub fn default_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("CODE_INDEX_DB") {
        return Ok(path.into());
    }
    let state = match std::env::var_os("XDG_STATE_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?)
            .join(".local/state"),
    };
    Ok(state.join("code-index/index.sqlite"))
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent().filter(|dir| !dir.exists()) {
            fs::create_dir_all(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        // Create the file private; SQLite gives its side files the same mode.
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("open {}", path.display()))?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(60))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        db.execute_batch(SCHEMA).context("create schema")?;
        Ok(Store { db })
    }

    /// A write transaction. It takes the write lock at once, so two processes
    /// syncing the same checkout run one after the other.
    pub(crate) fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    pub fn namespace(&self, root: &Path) -> Result<Option<Namespace>> {
        Ok(self
            .db
            .query_row(
                "SELECT id FROM namespaces WHERE root = ?1",
                [root_key(root)?],
                |row| row.get(0),
            )
            .optional()?
            .map(Namespace))
    }

    pub fn status(&self, namespace: Namespace, model: &str) -> Result<Status> {
        Ok(self.db.query_row(
            "SELECT n.root, n.root_hash, n.synced_at,
               (SELECT count(*) FROM files WHERE namespace = n.id),
               (SELECT count(*) FROM chunks c JOIN files f ON f.id = c.file WHERE f.namespace = n.id),
               (SELECT count(*) FROM chunks c JOIN files f ON f.id = c.file
                  JOIN vectors v ON v.model = ?2 AND v.hash = c.hash WHERE f.namespace = n.id)
             FROM namespaces n WHERE n.id = ?1",
            params![namespace.0, model],
            |row| {
                Ok(Status {
                    root: row.get(0)?,
                    root_hash: row.get(1)?,
                    synced_at_unix: row.get(2)?,
                    files: row.get(3)?,
                    chunks: row.get(4)?,
                    chunks_with_vectors: row.get(5)?,
                })
            },
        )?)
    }

    /// Forgets a checkout and any vectors no other checkout uses.
    pub fn remove(&mut self, namespace: Namespace) -> Result<()> {
        let tx = self.write()?;
        let paths: Vec<String> = tx
            .prepare("SELECT path FROM files WHERE namespace = ?1")?
            .query_map([namespace.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for path in paths {
            remove_file(&tx, namespace, &path)?;
        }
        tx.execute("DELETE FROM namespaces WHERE id = ?1", [namespace.0])?;
        tx.execute(
            "DELETE FROM vectors WHERE hash NOT IN (SELECT hash FROM chunks)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Chunks of a checkout that have no vector yet, one row per distinct hash.
    pub fn missing_vectors(
        &self,
        namespace: Namespace,
        model: &str,
        limit: usize,
    ) -> Result<Vec<Location>> {
        let mut statement = self.db.prepare(
            "SELECT f.path, min(c.start_line), c.end_line, c.hash
             FROM chunks c JOIN files f ON f.id = c.file
             WHERE f.namespace = ?1
               AND NOT EXISTS (SELECT 1 FROM vectors v WHERE v.model = ?2 AND v.hash = c.hash)
             GROUP BY c.hash ORDER BY f.path, c.start_line LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![namespace.0, model, i64::try_from(limit).unwrap_or(i64::MAX)],
            location,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_vectors(&mut self, model: &str, vectors: &[(String, Vec<i8>)]) -> Result<()> {
        let tx = self.write()?;
        for (hash, vector) in vectors {
            let bytes: Vec<u8> = vector.iter().map(|&value| value as u8).collect();
            tx.execute(
                "INSERT OR REPLACE INTO vectors(model, hash, vector) VALUES(?1, ?2, ?3)",
                params![model, hash, bytes],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Reads `(path, start, end, hash)` from the first four columns.
pub(crate) fn location(row: &rusqlite::Row<'_>) -> rusqlite::Result<Location> {
    Ok(Location {
        path: row.get(0)?,
        start_line: row.get::<_, i64>(1)? as usize,
        end_line: row.get::<_, i64>(2)? as usize,
        hash: row.get(3)?,
    })
}

fn root_key(root: &Path) -> Result<&str> {
    root.to_str()
        .ok_or_else(|| anyhow!("checkout path is not UTF-8: {}", root.display()))
}

pub(crate) fn ensure_namespace(tx: &Transaction<'_>, root: &Path) -> Result<Namespace> {
    let key = root_key(root)?;
    tx.execute("INSERT OR IGNORE INTO namespaces(root) VALUES(?1)", [key])?;
    Ok(Namespace(tx.query_row(
        "SELECT id FROM namespaces WHERE root = ?1",
        [key],
        |row| row.get(0),
    )?))
}

pub(crate) fn load_tree(tx: &Transaction<'_>, namespace: Namespace) -> Result<Tree> {
    let mut statement = tx.prepare(
        "SELECT path, hash, size, mtime_ns, ctime_ns, inode FROM files WHERE namespace = ?1",
    )?;
    let files = statement
        .query_map([namespace.0], |row| {
            Ok((
                row.get(0)?,
                FileNode {
                    hash: row.get(1)?,
                    stat: Stat {
                        size: row.get(2)?,
                        mtime_ns: row.get(3)?,
                        ctime_ns: row.get(4)?,
                        inode: row.get(5)?,
                    },
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Tree { files })
}

pub(crate) fn remove_file(tx: &Transaction<'_>, namespace: Namespace, path: &str) -> Result<()> {
    let file: Option<i64> = tx
        .prepare_cached("SELECT id FROM files WHERE namespace = ?1 AND path = ?2")?
        .query_row(params![namespace.0, path], |row| row.get(0))
        .optional()?;
    if let Some(file) = file {
        tx.prepare_cached(
            "DELETE FROM words WHERE rowid IN (SELECT id FROM chunks WHERE file = ?1)",
        )?
        .execute([file])?;
        tx.prepare_cached("DELETE FROM trigrams WHERE rowid = ?1")?
            .execute([file])?;
        tx.prepare_cached("DELETE FROM files WHERE id = ?1")?
            .execute([file])?;
    }
    Ok(())
}

pub(crate) fn insert_file(
    tx: &Transaction<'_>,
    namespace: Namespace,
    path: &str,
    node: &FileNode,
    text: &str,
    chunks: &[Chunk],
) -> Result<()> {
    remove_file(tx, namespace, path)?;
    tx.prepare_cached(
        "INSERT INTO files(namespace, path, hash, size, mtime_ns, ctime_ns, inode)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        namespace.0,
        path,
        node.hash,
        node.stat.size,
        node.stat.mtime_ns,
        node.stat.ctime_ns,
        node.stat.inode
    ])?;
    let file = tx.last_insert_rowid();
    tx.prepare_cached("INSERT INTO trigrams(rowid, body) VALUES(?1, ?2)")?
        .execute(params![file, text])?;
    let path_words = crate::search::index_words(path);
    for chunk in chunks {
        tx.prepare_cached(
            "INSERT INTO chunks(file, start_line, end_line, hash) VALUES(?1, ?2, ?3, ?4)",
        )?
        .execute(params![
            file,
            chunk.start_line as i64,
            chunk.end_line as i64,
            chunk.hash
        ])?;
        let id = tx.last_insert_rowid();
        tx.prepare_cached("INSERT INTO words(rowid, body, path) VALUES(?1, ?2, ?3)")?
            .execute(params![
                id,
                crate::search::index_words(&chunk.text),
                path_words
            ])?;
    }
    Ok(())
}

pub(crate) fn refresh_stat(
    tx: &Transaction<'_>,
    namespace: Namespace,
    path: &str,
    stat: &Stat,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE files SET size = ?3, mtime_ns = ?4, ctime_ns = ?5, inode = ?6
         WHERE namespace = ?1 AND path = ?2",
    )?
    .execute(params![
        namespace.0,
        path,
        stat.size,
        stat.mtime_ns,
        stat.ctime_ns,
        stat.inode
    ])?;
    Ok(())
}
