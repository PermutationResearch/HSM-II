//! Segmented append-only dialogue store (runtime program Phase B, Task 7).
//!
//! Persists `hsm_core::dialogue_event::DialogueEvent` streams as bounded NDJSON
//! segments with per-frame integrity (payload SHA-256 via the event contract,
//! plus a frame checksum and previous-frame hash chain), a rebuildable sparse
//! index, atomic manifest replacement, incomplete-tail truncation, and
//! mid-segment corruption quarantine. Clean-room: designed from HSM
//! requirements only.

use fs2::FileExt;
use hsm_core::dialogue_event::{DialogueEvent, DialogueEventId, DialogueThread};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Maximum events per segment file before rolling to the next.
const SEGMENT_MAX_EVENTS: usize = 256;
/// Maximum bytes a single frame may occupy (bounded frame reads).
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_BATCH_BYTES: usize = 4 * MAX_FRAME_BYTES;

#[derive(Debug)]
pub enum DialogueStoreError {
    Io(std::io::Error),
    Serde(serde_json::Error),
    /// The path is (or traverses) a symlink — refused.
    SymlinkRefused(PathBuf),
    /// A frame exceeded the bounded read limit.
    FrameTooLarge {
        segment: u64,
        line: usize,
    },
    /// Structural validation of the recovered thread failed.
    Tree(String),
}

impl std::fmt::Display for DialogueStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "dialogue store io: {e}"),
            Self::Serde(e) => write!(f, "dialogue store serde: {e}"),
            Self::SymlinkRefused(p) => write!(f, "symlink refused: {}", p.display()),
            Self::FrameTooLarge { segment, line } => {
                write!(f, "frame too large in segment {segment} line {line}")
            }
            Self::Tree(e) => write!(f, "dialogue tree invalid: {e}"),
        }
    }
}
impl std::error::Error for DialogueStoreError {}
impl From<std::io::Error> for DialogueStoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for DialogueStoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Serde(e)
    }
}

/// One NDJSON line: the event plus chain/checksum fields.
#[derive(Serialize, Deserialize)]
struct Frame {
    event: DialogueEvent,
    /// SHA-256 hex of the previous frame's `frame_hash` ("" for the first).
    prev_frame_hash: String,
    /// SHA-256 hex over canonical event JSON + prev_frame_hash.
    frame_hash: String,
}

fn frame_hash(event: &DialogueEvent, prev: &str) -> Result<String, serde_json::Error> {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(event)?);
    hasher.update(prev.as_bytes());
    Ok(format!("{:x}", hasher.finalize()))
}

/// Report of what recovery had to do while opening a store.
#[derive(Debug, Default, Clone, Serialize)]
pub struct RecoveryReport {
    pub truncated_tail_lines: usize,
    pub quarantined_segments: Vec<u64>,
    pub index_rebuilt: bool,
}

/// Provenance stamped on a forked store (Task 9).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ForkProvenance {
    pub source_dir: PathBuf,
    pub source_event: DialogueEventId,
}

/// Sparse index + head pointer, replaced atomically.
#[derive(Debug, Serialize, Deserialize, Default)]
struct Manifest {
    /// segment id -> (first_sequence, event_count)
    segments: Vec<(u64, u64, usize)>,
    last_frame_hash: String,
    event_count: usize,
    /// Explicitly selected active leaf; `None` = highest-sequence leaf.
    #[serde(default)]
    active_leaf: Option<DialogueEventId>,
    /// Set when this store was forked from another store.
    #[serde(default)]
    fork_provenance: Option<ForkProvenance>,
}

#[derive(Debug)]
pub struct DialogueStore {
    dir: PathBuf,
    manifest: Manifest,
    lock: fs::File,
    pub recovery: RecoveryReport,
}

fn refuse_symlinks(path: &Path) -> Result<(), DialogueStoreError> {
    if path.exists() && path.symlink_metadata()?.file_type().is_symlink() {
        return Err(DialogueStoreError::SymlinkRefused(path.to_path_buf()));
    }
    Ok(())
}

impl Drop for DialogueStore {
    fn drop(&mut self) {
        // A child between fork and exec can retain the file description beyond
        // close. Release ownership now so a snapshot can be reopened immediately.
        let _ = FileExt::unlock(&self.lock);
    }
}

impl DialogueStore {
    fn segment_path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("segment-{id:08}.ndjson"))
    }

    /// Open (or create) a store, recovering from missing index, torn tails,
    /// and mid-segment corruption. Holds an exclusive per-session lock file.
    pub fn open(dir: &Path) -> Result<Self, DialogueStoreError> {
        refuse_symlinks(dir)?;
        fs::create_dir_all(dir)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".lock"))?;
        // A lock-file name is not ownership. Recovery may truncate files, so
        // every opener must own the OS lock before inspecting journal bytes.
        // Fail promptly on contention rather than blocking an async host thread.
        lock.try_lock_exclusive()?;
        let mut store = Self {
            dir: dir.to_path_buf(),
            manifest: Manifest::default(),
            lock,
            recovery: RecoveryReport::default(),
        };
        store.recover()?;
        store.replay_pending_batch()?;
        Ok(store)
    }

    /// Rebuild manifest from segment files (missing-index rebuild), truncating
    /// torn tails and quarantining mid-segment corruption.
    fn recover(&mut self) -> Result<(), DialogueStoreError> {
        let manifest_path = self.dir.join("manifest.json");
        self.recovery.index_rebuilt = !manifest_path.exists();
        // Selection/provenance survive index rebuilds.
        let prior: Manifest = fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let mut ids: Vec<u64> = fs::read_dir(&self.dir)?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.strip_prefix("segment-")?
                    .strip_suffix(".ndjson")?
                    .parse()
                    .ok()
            })
            .collect();
        ids.sort_unstable();

        let mut manifest = Manifest::default();
        let mut prev_hash = String::new();
        'segments: for id in ids {
            let path = self.segment_path(id);
            refuse_symlinks(&path)?;
            let raw = fs::read_to_string(&path)?;
            let mut good: Vec<String> = Vec::new();
            let mut first_seq = None;
            for (line_no, line) in raw.lines().enumerate() {
                if line.len() > MAX_FRAME_BYTES {
                    return Err(DialogueStoreError::FrameTooLarge {
                        segment: id,
                        line: line_no,
                    });
                }
                let parsed: Result<Frame, _> = serde_json::from_str(line);
                let valid = parsed.as_ref().ok().is_some_and(|f| {
                    f.prev_frame_hash == prev_hash
                        && frame_hash(&f.event, &f.prev_frame_hash).ok().as_deref()
                            == Some(f.frame_hash.as_str())
                        && f.event.payload_hash_is_valid()
                });
                if !valid {
                    let is_tail = line_no + 1 == raw.lines().count() && id == *ids_last(&self.dir)?;
                    if is_tail {
                        // Torn final write: truncate it away.
                        self.recovery.truncated_tail_lines += 1;
                        write_synced(&path, format!("{}\n", good.join("\n")).as_bytes())?;
                        if good.is_empty() {
                            fs::remove_file(&path)?;
                        }
                        break;
                    }
                    // Mid-segment corruption: quarantine this segment and stop
                    // recovery at the last verified frame.
                    fs::rename(&path, self.dir.join(format!("segment-{id:08}.quarantine")))?;
                    self.recovery.quarantined_segments.push(id);
                    break 'segments;
                }
                let frame = parsed.expect("validated");
                prev_hash = frame.frame_hash.clone();
                first_seq.get_or_insert(frame.event.sequence);
                manifest.event_count += 1;
                good.push(line.to_string());
            }
            // append writes JSON and its newline separately. A crash between
            // them leaves a valid final frame that must be terminated before
            // replay appends another frame, or the two JSON objects concatenate.
            if !raw.ends_with('\n') && good.len() == raw.lines().count() && !good.is_empty() {
                write_synced(&path, format!("{raw}\n").as_bytes())?;
            }
            if let Some(first) = first_seq {
                manifest.segments.push((id, first, good.len()));
            }
        }
        manifest.last_frame_hash = prev_hash;
        manifest.active_leaf = prior.active_leaf;
        manifest.fork_provenance = prior.fork_provenance;
        self.manifest = manifest;
        self.write_manifest()?;
        Ok(())
    }

    /// Atomic manifest replacement (write temp + rename).
    fn write_manifest(&self) -> Result<(), DialogueStoreError> {
        let tmp = self.dir.join("manifest.json.tmp");
        write_synced(&tmp, &serde_json::to_vec_pretty(&self.manifest)?)?;
        fs::rename(&tmp, self.dir.join("manifest.json"))?;
        sync_directory(&self.dir)?;
        Ok(())
    }

    /// Accept a complete bounded batch before writing any of its frames.
    /// An interrupted batch is replayed under exclusive ownership at open.
    pub fn append_batch(&mut self, events: &[DialogueEvent]) -> Result<(), DialogueStoreError> {
        if events.is_empty() {
            return Ok(());
        }
        let path = self.dir.join("pending-batch.json");
        if path.exists() {
            return Err(DialogueStoreError::Tree(
                "unfinished batch requires reopen".into(),
            ));
        }
        let raw = serde_json::to_vec(events)?;
        if raw.len() > MAX_BATCH_BYTES || events.len() > SEGMENT_MAX_EVENTS {
            return Err(DialogueStoreError::Tree(
                "batch exceeds storage bounds".into(),
            ));
        }
        self.validate_batch(events)?;
        let tmp = self.dir.join("pending-batch.json.tmp");
        write_synced(&tmp, &raw)?;
        fs::rename(tmp, &path)?;
        sync_directory(&self.dir)?;
        self.replay_pending_batch()
    }

    fn validate_batch(&self, batch: &[DialogueEvent]) -> Result<(), DialogueStoreError> {
        let mut events = self.load_events()?;
        let mut batch_ids = std::collections::BTreeSet::new();
        // A replay may already have persisted a prefix. Event identity must
        // match exactly; a reused id cannot silently stand for another frame.
        let mut missing = false;
        for event in batch {
            if !batch_ids.insert(event.event_id) {
                return Err(DialogueStoreError::Tree("duplicate batch event id".into()));
            }
            if let Some(existing) = events.iter().find(|e| e.event_id == event.event_id) {
                if missing || existing != event {
                    return Err(DialogueStoreError::Tree("conflicting batch replay".into()));
                }
            } else {
                missing = true;
                events.push(event.clone());
            }
            let frame = Frame {
                event: event.clone(),
                prev_frame_hash: "0".repeat(64),
                frame_hash: "0".repeat(64),
            };
            if !event.payload_hash_is_valid() || serde_json::to_vec(&frame)?.len() > MAX_FRAME_BYTES
            {
                return Err(DialogueStoreError::Tree("invalid batch frame".into()));
            }
        }
        if let Some(first) = events.first() {
            DialogueThread::from_events(first.company_id, first.thread_id, events)
                .map_err(|e| DialogueStoreError::Tree(format!("{e:?}")))?;
        }
        Ok(())
    }

    fn replay_pending_batch(&mut self) -> Result<(), DialogueStoreError> {
        let path = self.dir.join("pending-batch.json");
        if !path.exists() {
            return Ok(());
        }
        refuse_symlinks(&path)?;
        if fs::metadata(&path)?.len() > MAX_BATCH_BYTES as u64 {
            return Err(DialogueStoreError::Tree(
                "pending batch exceeds storage bounds".into(),
            ));
        }
        let batch: Vec<DialogueEvent> = serde_json::from_slice(&fs::read(&path)?)?;
        if batch.is_empty() || batch.len() > SEGMENT_MAX_EVENTS {
            return Err(DialogueStoreError::Tree(
                "invalid pending batch size".into(),
            ));
        }
        self.validate_batch(&batch)?;
        let committed = self.load_events()?;
        for event in &batch {
            if !committed.iter().any(|e| e.event_id == event.event_id) {
                self.append_one(event)?;
            }
        }
        self.manifest.active_leaf = batch.last().map(|event| event.event_id);
        self.write_manifest()?;
        fs::remove_file(path)?;
        sync_directory(&self.dir)?;
        Ok(())
    }

    /// Append one event; rolls to a new bounded segment when full.
    ///
    /// Branching contract (Task 9): a non-root event may only attach to an
    /// existing committed event — never to a speculative or foreign id.
    pub fn append(&mut self, event: &DialogueEvent) -> Result<(), DialogueStoreError> {
        if self.dir.join("pending-batch.json").exists() {
            return Err(DialogueStoreError::Tree(
                "unfinished batch requires reopen".into(),
            ));
        }
        self.append_one(event)
    }

    fn append_one(&mut self, event: &DialogueEvent) -> Result<(), DialogueStoreError> {
        if !event.payload_hash_is_valid() {
            return Err(DialogueStoreError::Tree("payload hash mismatch".into()));
        }
        match event.parent_id {
            None if self.manifest.event_count > 0 => {
                return Err(DialogueStoreError::Tree(
                    "second root refused: non-empty store requires a parent".into(),
                ));
            }
            Some(parent) => {
                let committed = self.load_events()?;
                if !committed.iter().any(|e| e.event_id == parent) {
                    return Err(DialogueStoreError::Tree(format!(
                        "branch parent {parent:?} is not a committed event"
                    )));
                }
            }
            None => {}
        }
        let frame = Frame {
            event: event.clone(),
            prev_frame_hash: self.manifest.last_frame_hash.clone(),
            frame_hash: frame_hash(event, &self.manifest.last_frame_hash)?,
        };
        let (seg_id, roll) = match self.manifest.segments.last() {
            Some((id, _, count)) if *count < SEGMENT_MAX_EVENTS => (*id, false),
            Some((id, _, _)) => (*id + 1, true),
            None => (0, true),
        };
        let line = serde_json::to_string(&frame)?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(DialogueStoreError::FrameTooLarge {
                segment: seg_id,
                line: 0,
            });
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.segment_path(seg_id))?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_data()?;
        if roll {
            self.manifest.segments.push((seg_id, event.sequence, 1));
        } else if let Some(last) = self.manifest.segments.last_mut() {
            last.2 += 1;
        }
        self.manifest.last_frame_hash = frame.frame_hash;
        self.manifest.event_count += 1;
        self.write_manifest()
    }

    /// Load every verified event in append order.
    pub fn load_events(&self) -> Result<Vec<DialogueEvent>, DialogueStoreError> {
        let mut events = Vec::with_capacity(self.manifest.event_count);
        for (id, _, _) in &self.manifest.segments {
            let raw = fs::read_to_string(self.segment_path(*id))?;
            for line in raw.lines() {
                let frame: Frame = serde_json::from_str(line)?;
                events.push(frame.event);
            }
        }
        Ok(events)
    }

    /// Restore the validated thread and its exact active head.
    pub fn load_thread(&self) -> Result<Option<DialogueThread>, DialogueStoreError> {
        let events = self.load_events()?;
        let Some(first) = events.first() else {
            return Ok(None);
        };
        DialogueThread::from_events(first.company_id, first.thread_id, events)
            .map(Some)
            .map_err(|e| DialogueStoreError::Tree(format!("{e:?}")))
    }

    pub fn event_count(&self) -> usize {
        self.manifest.event_count
    }

    /// Hash of the most recently appended frame — the head of the
    /// previous-frame hash chain, and the value a signed checkpoint commits to
    /// (bead `hsm-collab-layer-trustworthy-core-eoqe.1`).
    ///
    /// Empty on a store that has never been appended to.
    pub fn chain_head(&self) -> &str {
        &self.manifest.last_frame_hash
    }

    // ── Task 9: branch, fork, resume, and rewind ─────────────────────────

    pub fn fork_provenance(&self) -> Option<&ForkProvenance> {
        self.manifest.fork_provenance.as_ref()
    }

    /// The active leaf: explicitly selected, else the highest-sequence leaf.
    pub fn active_leaf_id(&self) -> Result<Option<DialogueEventId>, DialogueStoreError> {
        if let Some(selected) = self.manifest.active_leaf {
            return Ok(Some(selected));
        }
        Ok(self
            .load_thread()?
            .and_then(|thread| thread.active_leaf().map(|event| event.event_id)))
    }

    /// Rewind/branch selection: ONLY changes the active leaf — no event is
    /// removed or rewritten. The target must be a committed event.
    pub fn rewind_to(&mut self, event_id: DialogueEventId) -> Result<(), DialogueStoreError> {
        let committed = self.load_events()?;
        if !committed.iter().any(|e| e.event_id == event_id) {
            return Err(DialogueStoreError::Tree(format!(
                "rewind target {event_id:?} is not a committed event"
            )));
        }
        self.manifest.active_leaf = Some(event_id);
        self.write_manifest()
    }

    /// Materialize the active branch only: the root→active-leaf path in
    /// chronological order. Sibling branches and anything after the branch
    /// point are excluded.
    pub fn materialize(&self) -> Result<Vec<DialogueEvent>, DialogueStoreError> {
        let events = self.load_events()?;
        let Some(leaf) = self.active_leaf_id()? else {
            return Ok(Vec::new());
        };
        let mut path = Vec::new();
        let mut cursor = Some(leaf);
        while let Some(id) = cursor {
            let event = events
                .iter()
                .find(|e| e.event_id == id)
                .ok_or_else(|| DialogueStoreError::Tree(format!("missing event {id:?}")))?;
            cursor = event.parent_id;
            path.push(event.clone());
        }
        path.reverse();
        Ok(path)
    }

    /// The most recent `n` turns of the active branch, chronological order.
    pub fn recent_window(&self, n: usize) -> Result<Vec<DialogueEvent>, DialogueStoreError> {
        let path = self.materialize()?;
        let skip = path.len().saturating_sub(n);
        Ok(path.into_iter().skip(skip).collect())
    }

    /// Fork: a NEW store seeded with the root→`at_event` path and provenance
    /// back to this store. The source store is never modified.
    pub fn fork_to(
        &self,
        new_dir: &Path,
        at_event: DialogueEventId,
    ) -> Result<DialogueStore, DialogueStoreError> {
        let events = self.load_events()?;
        if !events.iter().any(|e| e.event_id == at_event) {
            return Err(DialogueStoreError::Tree(format!(
                "fork point {at_event:?} is not a committed event"
            )));
        }
        let mut fork = DialogueStore::open(new_dir)?;
        if fork.event_count() > 0 {
            return Err(DialogueStoreError::Tree(
                "fork target directory already contains events".into(),
            ));
        }
        // Path root→at_event, replayed as a fresh frame chain.
        let mut path = Vec::new();
        let mut cursor = Some(at_event);
        while let Some(id) = cursor {
            let event = events
                .iter()
                .find(|e| e.event_id == id)
                .ok_or_else(|| DialogueStoreError::Tree(format!("missing event {id:?}")))?;
            cursor = event.parent_id;
            path.push(event.clone());
        }
        path.reverse();
        for event in &path {
            fork.append(event)?;
        }
        fork.manifest.fork_provenance = Some(ForkProvenance {
            source_dir: self.dir.clone(),
            source_event: at_event,
        });
        fork.write_manifest()?;
        Ok(fork)
    }
}

fn write_synced(path: &Path, raw: &[u8]) -> Result<(), std::io::Error> {
    let mut file = fs::File::create(path)?;
    file.write_all(raw)?;
    file.sync_all()
}

fn sync_directory(path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

fn ids_last(dir: &Path) -> Result<Box<u64>, DialogueStoreError> {
    let mut max = 0u64;
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name().to_string_lossy().to_string();
        if let Some(id) = name
            .strip_prefix("segment-")
            .and_then(|s| s.strip_suffix(".ndjson"))
            .and_then(|s| s.parse().ok())
        {
            max = max.max(id);
        }
    }
    Ok(Box::new(max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_core::dialogue_event::{DialogueEventId, DialogueEventPayload, ThreadId};
    use hsm_core::CompanyId;
    use uuid::Uuid;

    fn event(seq: u64, id: u128, parent: Option<u128>) -> DialogueEvent {
        let payload = if seq == 0 {
            DialogueEventPayload::Header {
                thread_title: "t".into(),
                created_by: "op".into(),
                provider: hsm_core::dialogue_event::ProviderRef {
                    provider: "anthropic".into(),
                    model: "claude-opus-4-8".into(),
                    credential_ref: None,
                },
            }
        } else {
            DialogueEventPayload::UserMessage {
                text: format!("m{seq}"),
            }
        };
        DialogueEvent::new(
            DialogueEventId::new(Uuid::from_u128(id)),
            parent.map(|p| DialogueEventId::new(Uuid::from_u128(p))),
            seq,
            1000 + seq,
            CompanyId::new(Uuid::from_u128(0xAA)),
            ThreadId::new(Uuid::from_u128(0xBB)),
            payload,
        )
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hsm-dlg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn seeded(name: &str, n: u64) -> (PathBuf, DialogueStore) {
        let dir = tmp(name);
        let mut store = DialogueStore::open(&dir).unwrap();
        for seq in 0..n {
            store
                .append(&event(
                    seq,
                    seq as u128 + 1,
                    (seq > 0).then_some(seq as u128),
                ))
                .unwrap();
        }
        (dir, store)
    }

    #[test]
    fn round_trip_restores_thread_and_active_head() {
        let (dir, store) = seeded("roundtrip", 5);
        drop(store);
        let store = DialogueStore::open(&dir).unwrap();
        let thread = store.load_thread().unwrap().unwrap();
        assert_eq!(thread.events().len(), 5);
        assert_eq!(thread.active_leaf().unwrap().sequence, 4);
        assert_eq!(thread.next_sequence(), 5);
    }

    #[test]
    fn missing_manifest_is_rebuilt_from_segments() {
        let (dir, store) = seeded("rebuild", 4);
        drop(store);
        fs::remove_file(dir.join("manifest.json")).unwrap();
        let store = DialogueStore::open(&dir).unwrap();
        assert!(store.recovery.index_rebuilt);
        assert_eq!(store.event_count(), 4);
    }

    #[test]
    fn incomplete_tail_is_truncated() {
        let (dir, store) = seeded("tail", 3);
        drop(store);
        let seg = dir.join("segment-00000000.ndjson");
        let mut raw = fs::read_to_string(&seg).unwrap();
        raw.push_str("{\"torn\":tru"); // torn partial write
        fs::write(&seg, raw).unwrap();
        let store = DialogueStore::open(&dir).unwrap();
        assert_eq!(store.recovery.truncated_tail_lines, 1);
        assert_eq!(store.event_count(), 3);
        assert!(store.load_thread().unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn duplicated_descriptor_does_not_hold_a_closed_store_lock() {
        let dir = tmp("inherited-lock");
        let writer = DialogueStore::open(&dir).unwrap();
        // Like a child between fork and exec, retain the file description.
        let inherited = writer.lock.try_clone().unwrap();
        assert!(DialogueStore::open(&dir).is_err());
        drop(writer);
        let reader = DialogueStore::open(&dir).expect("immediate snapshot verification");
        drop(inherited);
        assert!(DialogueStore::open(&dir).is_err());
        drop(reader);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_open_cannot_recover_an_owned_partial_append() {
        let (dir, owner) = seeded("owned-tail", 3);
        let segment = dir.join("segment-00000000.ndjson");
        let mut raw = fs::read_to_string(&segment).unwrap();
        raw.push_str("{\"unfinished_writer\":");
        fs::write(&segment, &raw).unwrap();

        let reader_dir = dir.clone();
        let reader = std::thread::spawn(move || DialogueStore::open(&reader_dir));
        let opened = reader.join().expect("reader must finish");
        assert!(opened.is_err(), "another owner must not run recovery");
        assert_eq!(
            fs::read_to_string(&segment).unwrap(),
            raw,
            "a spectator must not truncate the owner's partial frame"
        );

        drop(owner);
        let recovered = DialogueStore::open(&dir).expect("recovery after release");
        assert_eq!(recovered.event_count(), 3);
        assert_eq!(recovered.recovery.truncated_tail_lines, 1);
    }

    #[test]
    fn opening_replays_an_interrupted_batch_at_each_append_boundary() {
        for written in 0..=3 {
            for torn in [false, true] {
                let (dir, mut store) = seeded(&format!("batch-{written}-{torn}"), 1);
                let events: Vec<_> = (1..=3)
                    .map(|seq| event(seq, seq as u128 + 1, Some(seq as u128)))
                    .collect();
                // An accepted batch intent survives before the first append and
                // remains until its last frame and active selection are durable.
                for next in events.iter().take(written) {
                    store.append(next).unwrap();
                }
                fs::write(
                    dir.join("pending-batch.json"),
                    serde_json::to_vec(&events).unwrap(),
                )
                .unwrap();
                if torn {
                    let mut file = fs::OpenOptions::new()
                        .append(true)
                        .open(dir.join("segment-00000000.ndjson"))
                        .unwrap();
                    file.write_all(b"{\"event\":").unwrap();
                    file.sync_all().unwrap();
                }
                drop(store);
                let store = DialogueStore::open(&dir).unwrap();
                assert_eq!(
                    store.event_count(),
                    4,
                    "crash after {written} frames must restore the full batch"
                );
                assert_eq!(store.materialize().unwrap().len(), 4);
                assert!(!dir.join("pending-batch.json").exists());
                drop(store);
                assert_eq!(
                    DialogueStore::open(&dir).unwrap().event_count(),
                    4,
                    "replay cannot duplicate frames"
                );
            }
        }
    }

    #[test]
    fn invalid_batch_cannot_partially_write_or_leave_a_replay_intent() {
        let (dir, mut store) = seeded("invalid-batch", 1);
        let batch = vec![event(1, 2, Some(1)), event(2, 3, Some(999))];
        assert!(store.append_batch(&batch).is_err());
        assert_eq!(store.event_count(), 1);
        assert!(!dir.join("pending-batch.json").exists());
        assert!(store
            .append_batch(&[batch[0].clone(), batch[0].clone()])
            .is_err());
        assert_eq!(store.event_count(), 1);
    }

    #[test]
    fn batch_recovery_handles_a_complete_frame_without_its_newline() {
        let (dir, mut store) = seeded("missing-newline", 1);
        let batch = vec![event(1, 2, Some(1)), event(2, 3, Some(2))];
        store.append(&batch[0]).unwrap();
        let segment = dir.join("segment-00000000.ndjson");
        let raw = fs::read(&segment).unwrap();
        fs::write(&segment, &raw[..raw.len() - 1]).unwrap();
        fs::write(
            dir.join("pending-batch.json"),
            serde_json::to_vec(&batch).unwrap(),
        )
        .unwrap();
        drop(store);
        let recovered = DialogueStore::open(&dir).unwrap();
        assert_eq!(recovered.load_thread().unwrap().unwrap().events().len(), 3);
    }

    #[test]
    fn mid_segment_corruption_is_quarantined() {
        let (dir, store) = seeded("quarantine", 4);
        drop(store);
        let seg = dir.join("segment-00000000.ndjson");
        let raw = fs::read_to_string(&seg).unwrap();
        let mut lines: Vec<&str> = raw.lines().collect();
        lines[1] = "{\"event\":\"corrupted\"}"; // mid-segment corruption
        fs::write(&seg, format!("{}\n", lines.join("\n"))).unwrap();
        let store = DialogueStore::open(&dir).unwrap();
        assert_eq!(store.recovery.quarantined_segments, vec![0]);
        assert_eq!(
            store.event_count(),
            1,
            "recovery stops at last verified frame"
        );
        assert!(dir.join("segment-00000000.quarantine").exists());
    }

    #[test]
    fn tampered_event_payload_fails_frame_verification() {
        let (dir, store) = seeded("tamper", 3);
        drop(store);
        let seg = dir.join("segment-00000000.ndjson");
        let raw = fs::read_to_string(&seg).unwrap().replace("m1", "mX");
        fs::write(&seg, raw).unwrap();
        let store = DialogueStore::open(&dir).unwrap();
        // Tampered middle frame == mid-segment corruption.
        assert_eq!(store.recovery.quarantined_segments, vec![0]);
    }

    #[test]
    fn segments_roll_at_bound_and_reload_exactly() {
        let n = (SEGMENT_MAX_EVENTS + 3) as u64;
        let (dir, store) = seeded("roll", n);
        assert!(store.event_count() == n as usize);
        drop(store);
        let store = DialogueStore::open(&dir).unwrap();
        assert_eq!(store.load_events().unwrap().len(), n as usize);
        assert!(dir.join("segment-00000001.ndjson").exists());
    }

    #[test]
    fn symlinked_store_dir_is_refused() {
        let real = tmp("symreal");
        fs::create_dir_all(&real).unwrap();
        let link = std::env::temp_dir().join(format!("hsm-dlg-symlink-{}", std::process::id()));
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(matches!(
            DialogueStore::open(&link),
            Err(DialogueStoreError::SymlinkRefused(_))
        ));
    }

    // ── Task 9: branch, fork, resume, rewind ─────────────────────────────

    #[test]
    fn rewind_only_changes_active_leaf_and_materialization_excludes_later_state() {
        let (dir, mut store) = seeded("rewind", 4); // chain ids 1←2←3←4
        let target = DialogueEventId::new(Uuid::from_u128(2)); // seq 1
        store.rewind_to(target).unwrap();
        assert_eq!(store.event_count(), 4, "rewind must not remove events");
        let path = store.materialize().unwrap();
        assert_eq!(path.len(), 2, "materialization stops at the branch point");
        assert_eq!(path.last().unwrap().event_id, target);

        // Branch: append a child of the rewound leaf; materialize follows it.
        store.append(&event(4, 99, Some(2))).unwrap();
        store
            .rewind_to(DialogueEventId::new(Uuid::from_u128(99)))
            .unwrap();
        let branch = store.materialize().unwrap();
        assert_eq!(
            branch.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            vec![0, 1, 4],
            "sibling branch state is excluded"
        );

        // Selection survives reopen.
        drop(store);
        let store = DialogueStore::open(&dir).unwrap();
        assert_eq!(
            store.active_leaf_id().unwrap(),
            Some(DialogueEventId::new(Uuid::from_u128(99)))
        );
    }

    #[test]
    fn branching_requires_a_committed_parent_and_a_single_root() {
        let (_dir, mut store) = seeded("branch-commit", 2);
        let orphan = event(2, 50, Some(42)); // unknown parent
        assert!(matches!(
            store.append(&orphan),
            Err(DialogueStoreError::Tree(_))
        ));
        let second_root = event(2, 51, None);
        assert!(matches!(
            store.append(&second_root),
            Err(DialogueStoreError::Tree(_))
        ));
    }

    #[test]
    fn fork_copies_path_with_provenance_and_leaves_source_untouched() {
        let (dir, store) = seeded("fork-src", 4);
        let fork_dir = tmp("fork-dst");
        let at = DialogueEventId::new(Uuid::from_u128(2));
        let fork = store.fork_to(&fork_dir, at).unwrap();
        assert_eq!(fork.event_count(), 2, "fork holds root→fork-point only");
        let provenance = fork.fork_provenance().expect("provenance");
        assert_eq!(provenance.source_event, at);
        assert_eq!(provenance.source_dir, dir);
        assert_eq!(store.event_count(), 4, "source is untouched");

        // Forking into a non-empty store is refused after ownership releases.
        drop(fork);
        assert!(matches!(
            store.fork_to(&fork_dir, at),
            Err(DialogueStoreError::Tree(_))
        ));
    }

    #[test]
    fn recent_window_returns_bounded_chronological_turns() {
        let (_dir, store) = seeded("window", 5);
        let window = store.recent_window(2).unwrap();
        assert_eq!(
            window.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(store.recent_window(50).unwrap().len(), 5);
    }
}
