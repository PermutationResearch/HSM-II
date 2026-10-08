//! Sequenced event log.
//!
//! Every observation the scanner acts on becomes an [`Event`] with a global
//! sequence number, a receive timestamp and its source's own sequence (slot,
//! update id, block). A single writer thread assigns `global_seq` and appends
//! events to an append-only WAL, so a run can be replayed through the same code.
//!
//! Record layout: `u32 len (LE) | u32 crc32(payload) (LE) | payload (bincode)`.
//! Files rotate by size and are named by the first `global_seq` they contain.
//! A torn record at the very end of the newest file (crash mid-write) is
//! tolerated and reported; corruption anywhere else is an error.

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, BufWriter, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub global_seq: u64,
    pub recv_ts_ns: u64,
    pub source: String,
    /// The source's own ordering key: Solana slot, book update id, block number.
    pub source_seq: u64,
    pub body: EventBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EventBody {
    /// One `getMultipleAccounts` response, in request order.
    AccountBatch {
        keys: Vec<[u8; 32]>,
        accounts: Vec<AccountRecord>,
    },
    /// Lane configuration needed to replay its ticks (JSON).
    LaneConfig {
        lane: String,
        config_json: String,
    },
    TickStart {
        lane: String,
        key: String,
    },
    /// `digest` fingerprints every pool quote the tick computed, for replay verification.
    TickEnd {
        lane: String,
        key: String,
        digest: u64,
        routes: u32,
        load_us: u64,
        route_us: u64,
    },
    /// Events dropped because the writer was saturated (the hot path never blocks).
    Gap {
        dropped: u64,
    },
    /// A lane-defined observation as JSON, e.g. Robinhood Chain `rh_block_seen`
    /// or `rh_pool_touched`. New variants go last: bincode encodes the variant
    /// index, so inserting one earlier would break replay of recorded WALs.
    Observation {
        kind: String,
        json: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AccountRecord {
    Missing,
    /// Same bytes as the last record for this key in this run.
    Unchanged,
    Data {
        owner: [u8; 32],
        lamports: u64,
        executable: bool,
        rent_epoch: u64,
        data: Vec<u8>,
    },
}

pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or_default()
}

pub struct WalWriter {
    dir: PathBuf,
    max_file_bytes: u64,
    file: Option<BufWriter<File>>,
    file_bytes: u64,
    last_seq: u64,
}

impl WalWriter {
    pub fn open(dir: &Path, max_file_bytes: u64) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut last_seq = 0;
        let mut file = None;
        let mut file_bytes = 0;
        let has_logs = fs::read_dir(dir)?
            .collect::<std::io::Result<Vec<_>>>()?
            .iter()
            .any(|entry| {
                entry.file_name().to_string_lossy().starts_with("wal-")
                    && entry.file_name().to_string_lossy().ends_with(".log")
            });
        if has_logs {
            let mut reader = WalReader::open(dir)?;
            while let Some(event) = reader.next_event()? {
                ensure!(
                    event.global_seq > last_seq,
                    "WAL sequence is not increasing"
                );
                last_seq = event.global_seq;
            }
            // Reader records the exact valid prefix; truncate only incomplete newest tail.
            let newest = reader
                .files
                .last()
                .cloned()
                .context("missing newest WAL file")?;
            if let Some((path, offset)) = reader.recovery_tail {
                let recovered = OpenOptions::new().write(true).open(path)?;
                recovered.set_len(offset)?;
                recovered.sync_data()?;
            }
            let existing = OpenOptions::new().append(true).open(newest)?;
            file_bytes = existing.metadata()?.len();
            file = Some(BufWriter::with_capacity(1 << 20, existing));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            max_file_bytes: max_file_bytes.max(1),
            file,
            file_bytes,
            last_seq,
        })
    }

    pub fn append(&mut self, event: &Event) -> Result<()> {
        ensure!(
            event.global_seq > self.last_seq,
            "WAL sequence must increase"
        );
        let payload = bincode::serialize(event).context("encoding WAL event")?;
        let len = u32::try_from(payload.len()).context("WAL event exceeds 4 GiB")?;
        ensure!(
            len <= 64 * 1024 * 1024,
            "WAL event exceeds 64 MiB recovery bound"
        );
        if self.file.is_none() || self.file_bytes >= self.max_file_bytes {
            self.rotate(event.global_seq)?;
        }
        let file = self.file.as_mut().expect("rotate opened a file");
        file.write_all(&len.to_le_bytes())?;
        file.write_all(&crc32fast::hash(&payload).to_le_bytes())?;
        file.write_all(&payload)?;
        self.file_bytes += 8 + u64::from(len);
        self.last_seq = event.global_seq;
        Ok(())
    }

    fn rotate(&mut self, first_seq: u64) -> Result<()> {
        self.flush()?;
        let path = self.dir.join(format!("wal-{first_seq:020}.log"));
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("creating {}", path.display()))?;
        self.file = Some(BufWriter::with_capacity(1 << 20, file));
        self.file_bytes = 0;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
            file.get_ref().sync_data()?;
        }
        Ok(())
    }
}

/// Reads every WAL file in `dir` in sequence order.
pub struct WalReader {
    files: Vec<PathBuf>,
    index: usize,
    current: Option<BufReader<File>>,
    /// Set when the newest file ends in an incomplete or corrupt record.
    pub torn_tail: bool,
    recovery_tail: Option<(PathBuf, u64)>,
}

impl WalReader {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("wal-") && name.ends_with(".log"))
            })
            .collect();
        files.sort();
        ensure!(!files.is_empty(), "no wal-*.log files in {}", dir.display());
        Ok(Self {
            files,
            index: 0,
            current: None,
            torn_tail: false,
            recovery_tail: None,
        })
    }

    pub fn next_event(&mut self) -> Result<Option<Event>> {
        loop {
            let Some(reader) = self.reader()? else {
                return Ok(None);
            };
            let offset = reader.stream_position()?;
            match read_record(reader)? {
                Record::Event(event) => return Ok(Some(event)),
                Record::EndOfFile => self.advance(),
                Record::Torn(reason) => {
                    self.recovery_tail = Some((self.files[self.index].clone(), offset));
                    self.torn(reason)?;
                }
            }
        }
    }

    fn reader(&mut self) -> Result<Option<&mut BufReader<File>>> {
        if self.current.is_none() {
            let Some(path) = self.files.get(self.index) else {
                return Ok(None);
            };
            self.current = Some(BufReader::with_capacity(1 << 20, File::open(path)?));
        }
        Ok(self.current.as_mut())
    }

    fn advance(&mut self) {
        self.current = None;
        self.index += 1;
    }

    /// A torn record is only acceptable at the end of the newest file.
    fn torn(&mut self, reason: &str) -> Result<()> {
        ensure!(
            self.index + 1 == self.files.len(),
            "corrupt WAL record in {} ({reason})",
            self.files[self.index].display()
        );
        self.torn_tail = true;
        self.advance();
        Ok(())
    }
}

enum Record {
    Event(Event),
    EndOfFile,
    Torn(&'static str),
}

fn read_record(reader: &mut impl Read) -> Result<Record> {
    let mut header = [0_u8; 8];
    match read_full(reader, &mut header)? {
        0 => return Ok(Record::EndOfFile),
        8 => {}
        _ => return Ok(Record::Torn("partial header")),
    }
    let len = u32::from_le_bytes(header[..4].try_into()?) as usize;
    ensure!(
        len <= 64 * 1024 * 1024,
        "WAL record exceeds 64 MiB recovery bound"
    );
    let crc = u32::from_le_bytes(header[4..].try_into()?);
    let mut payload = vec![0_u8; len];
    if read_full(reader, &mut payload)? != len {
        return Ok(Record::Torn("partial payload"));
    }
    if crc32fast::hash(&payload) != crc {
        anyhow::bail!("WAL checksum mismatch");
    }
    Ok(Record::Event(
        bincode::deserialize(&payload).context("decoding WAL event")?,
    ))
}

fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(filled)
}

struct Pending {
    recv_ts_ns: u64,
    source: String,
    source_seq: u64,
    body: EventBody,
}

/// Handle for producers. `record` never blocks: when the writer's queue is full
/// the event is dropped, counted, and a `Gap` event marks the hole in the log.
#[derive(Clone)]
pub struct Sequencer {
    sender: SyncSender<Pending>,
    dropped: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
    failed: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<thread::JoinHandle<Result<()>>>>>,
}

impl Sequencer {
    /// Starts the single writer thread. `sink` (if any) receives every sequenced
    /// event after it is appended; it must not block (use a bounded channel).
    pub fn start(
        dir: &Path,
        max_file_bytes: u64,
        queue: usize,
        sink: Option<SyncSender<Event>>,
    ) -> Result<Self> {
        let mut wal = WalWriter::open(dir, max_file_bytes)?;
        let (sender, receiver) = mpsc::sync_channel(queue.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        let written = Arc::new(AtomicU64::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let thread_failed = failed.clone();
        let (thread_dropped, thread_written) = (dropped.clone(), written.clone());
        let writer = thread::Builder::new()
            .name("wal-sequencer".to_owned())
            .spawn(move || {
                let result =
                    writer_loop(&mut wal, receiver, &thread_dropped, &thread_written, sink);
                if let Err(error) = &result {
                    thread_failed.store(true, Ordering::Release);
                    eprintln!("WAL sequencer stopped: {error:#}");
                }
                result
            })
            .context("starting WAL sequencer thread")?;
        Ok(Self {
            sender,
            dropped,
            written,
            failed,
            writer: Arc::new(Mutex::new(Some(writer))),
        })
    }

    pub fn record(&self, source: &str, source_seq: u64, body: EventBody) {
        let pending = Pending {
            recv_ts_ns: now_ns(),
            source: source.to_owned(),
            source_seq,
            body,
        };
        match self.sender.try_send(pending) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Flushes and joins the writer after the final producer handle is retired.
    pub fn shutdown(self) -> Result<()> {
        ensure!(
            Arc::strong_count(&self.writer) == 1,
            "retire all sequencer clones before shutdown"
        );
        let Self { sender, writer, .. } = self;
        drop(sender);
        let handle = writer
            .lock()
            .map_err(|_| anyhow::anyhow!("writer handle poisoned"))?
            .take()
            .context("writer already joined")?;
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("WAL writer panicked"))?
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }
}

const FLUSH_EVERY: Duration = Duration::from_millis(200);

fn writer_loop(
    wal: &mut WalWriter,
    receiver: Receiver<Pending>,
    dropped: &AtomicU64,
    written: &AtomicU64,
    sink: Option<SyncSender<Event>>,
) -> Result<()> {
    let mut global_seq = wal.last_seq;
    let mut reported_drops = 0_u64;
    let mut last_flush = Instant::now();
    let mut emit = |wal: &mut WalWriter,
                    source: String,
                    source_seq: u64,
                    recv_ts_ns: u64,
                    body: EventBody|
     -> Result<()> {
        global_seq += 1;
        let event = Event {
            global_seq,
            recv_ts_ns,
            source,
            source_seq,
            body,
        };
        wal.append(&event)?;
        written.fetch_add(1, Ordering::Relaxed);
        if let Some(sink) = &sink {
            // Analytics may lag or be down; it never back-pressures the log.
            let _ = sink.try_send(event);
        }
        Ok(())
    };
    loop {
        let pending = match receiver.recv_timeout(FLUSH_EVERY) {
            Ok(pending) => Some(pending),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return wal.flush(),
        };
        let total_dropped = dropped.load(Ordering::Relaxed);
        if total_dropped > reported_drops {
            emit(
                wal,
                "sequencer".to_owned(),
                0,
                now_ns(),
                EventBody::Gap {
                    dropped: total_dropped - reported_drops,
                },
            )?;
            reported_drops = total_dropped;
        }
        if let Some(pending) = pending {
            emit(
                wal,
                pending.source,
                pending.source_seq,
                pending.recv_ts_ns,
                pending.body,
            )?;
        }
        if last_flush.elapsed() >= FLUSH_EVERY {
            wal.flush()?;
            last_flush = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wal-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn event(seq: u64, data: Vec<u8>) -> Event {
        Event {
            global_seq: seq,
            recv_ts_ns: seq * 10,
            source: "test".to_owned(),
            source_seq: seq,
            body: EventBody::AccountBatch {
                keys: vec![[seq as u8; 32]],
                accounts: vec![AccountRecord::Data {
                    owner: [1; 32],
                    lamports: 5,
                    executable: false,
                    rent_epoch: 0,
                    data,
                }],
            },
        }
    }

    fn read_all(dir: &Path) -> (Vec<Event>, bool) {
        let mut reader = WalReader::open(dir).unwrap();
        let mut events = Vec::new();
        while let Some(event) = reader.next_event().unwrap() {
            events.push(event);
        }
        (events, reader.torn_tail)
    }

    #[test]
    fn round_trips_across_rotated_files_in_order() {
        let dir = temp_dir("rotate");
        let mut writer = WalWriter::open(&dir, 200).unwrap();
        let written: Vec<Event> = (1..=10)
            .map(|seq| event(seq, vec![seq as u8; 100]))
            .collect();
        for event in &written {
            writer.append(event).unwrap();
        }
        writer.flush().unwrap();
        assert!(
            fs::read_dir(&dir).unwrap().count() > 1,
            "200-byte limit must rotate files"
        );
        let (read, torn) = read_all(&dir);
        assert_eq!(read, written);
        assert!(!torn);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_tail_is_tolerated_but_mid_log_corruption_is_not() {
        let dir = temp_dir("torn");
        let mut writer = WalWriter::open(&dir, 1 << 20).unwrap();
        for seq in 1..=3 {
            writer.append(&event(seq, vec![7; 50])).unwrap();
        }
        writer.flush().unwrap();
        drop(writer);
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let bytes = fs::read(&path).unwrap();
        // Crash mid-write: drop the last 10 bytes of the final record.
        fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
        let (read, torn) = read_all(&dir);
        assert_eq!(read.len(), 2, "the two complete records survive");
        assert!(torn);

        // Flip a byte inside the first record: checksum must catch it, and since a
        // later file exists, it is corruption, not a torn tail.
        let mut damaged = bytes.clone();
        damaged[20] ^= 0xFF;
        fs::write(&path, &damaged).unwrap();
        fs::write(dir.join("wal-99999999999999999999.log"), b"").unwrap();
        let mut reader = WalReader::open(&dir).unwrap();
        assert!(
            reader.next_event().is_err(),
            "checksum mismatch before the last file is an error"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_variant_encodings_are_stable_and_observations_round_trip() {
        // Pinned bytes of a `Gap` recorded before `Observation` existed: variant
        // index 4 (u32 LE) then `dropped` (u64 LE). Replay of old WALs relies on it.
        let gap = EventBody::Gap { dropped: 7 };
        assert_eq!(
            bincode::serialize(&gap).unwrap(),
            [4, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0]
        );
        let observation = EventBody::Observation {
            kind: "rh_block_seen".to_owned(),
            json: r#"{"number":1}"#.to_owned(),
        };
        let bytes = bincode::serialize(&observation).unwrap();
        assert_eq!(&bytes[..4], [5, 0, 0, 0]);
        assert_eq!(
            bincode::deserialize::<EventBody>(&bytes).unwrap(),
            observation
        );
    }

    #[test]
    fn sequencer_assigns_global_sequence_and_feeds_the_sink() {
        let dir = temp_dir("sequencer");
        let (sink, sink_rx) = mpsc::sync_channel(16);
        let sequencer = Sequencer::start(&dir, 1 << 20, 16, Some(sink)).unwrap();
        for slot in [500, 400, 600] {
            sequencer.record(
                "solana_rpc",
                slot,
                EventBody::TickStart {
                    lane: "l".to_owned(),
                    key: "k".to_owned(),
                },
            );
        }
        let received: Vec<Event> = (0..3)
            .map(|_| sink_rx.recv_timeout(Duration::from_secs(2)).unwrap())
            .collect();
        assert_eq!(
            received.iter().map(|e| e.global_seq).collect::<Vec<_>>(),
            [1, 2, 3],
            "arrival order, not source order"
        );
        assert_eq!(
            received.iter().map(|e| e.source_seq).collect::<Vec<_>>(),
            [500, 400, 600]
        );
        sequencer.shutdown().unwrap();
        let (read, _) = read_all(&dir);
        assert_eq!(read, received, "the WAL holds exactly what the sink saw");
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn restart_recovers_sequence_and_torn_tail() {
        let dir = temp_dir("restart");
        let mut writer = WalWriter::open(&dir, 1 << 20).unwrap();
        writer.append(&event(1, vec![1])).unwrap();
        writer.flush().unwrap();
        drop(writer);
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[1, 2])
            .unwrap();
        let (sink, rx) = mpsc::sync_channel(1);
        let sequencer = Sequencer::start(&dir, 1 << 20, 1, Some(sink)).unwrap();
        sequencer.record("test", 2, EventBody::Gap { dropped: 0 });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap().global_seq,
            2
        );
        sequencer.shutdown().unwrap();
        let (events, torn) = read_all(&dir);
        assert_eq!(events.len(), 2);
        assert!(!torn);
        fs::remove_dir_all(dir).unwrap();
    }
}
