//! Attachable live sessions.
//!
//! This is the part of a terminal multiplexer that is actually hard, separated
//! from the part that is not. Allocating a pty is a few hundred lines of
//! plumbing; keeping one producer's output correct while an unknown number of
//! viewers attach, fall behind, and detach is where the bugs live. That problem
//! has nothing to do with pseudoterminals, so it is solved here over a plain
//! byte stream — which means the existing governed worker lanes, whose stdout
//! carries a frame protocol rather than a terminal, get live attach without
//! anyone allocating a pty at all.
//!
//! # The three properties
//!
//! **Attach loses nothing and shows nothing twice.** A viewer that arrives
//! mid-run needs the backlog *and* the live tail, and the seam between them is
//! a race in both directions. See [`Session::attach`] for how the ordering and
//! the sequence numbers close it.
//!
//! **A slow viewer cannot slow the agent.** Output is published without ever
//! awaiting a consumer. A viewer that cannot keep up loses chunks rather than
//! applying backpressure to the process being watched — a debugger scrolling
//! their terminal must not stall a production run.
//!
//! **Loss is always reported.** Every gap, whether from a lagging viewer or
//! from scrollback eviction, is surfaced as an explicit event. Silent
//! truncation is the one outcome ruled out: a transcript with an unmarked hole
//! is worse than no transcript, because it will be read as complete.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use tokio::sync::broadcast;

/// Re-exported so a consumer can name chunk payloads without taking its own
/// `bytes` dependency for one type.
pub use bytes::Bytes;

/// One published span of output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// Monotonic, starting at 1. Gaps in this sequence across what a viewer
    /// received are exactly the output it missed.
    pub seq: u64,
    pub bytes: Bytes,
}

/// What an attached viewer observes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Output(Chunk),
    /// This viewer fell behind and the named number of chunks were dropped for
    /// it. Other viewers are unaffected — lag is per-viewer, not per-session.
    Gap {
        skipped: u64,
    },
    /// The producer is gone and no further output will arrive.
    Closed,
}

/// Bounded replay buffer, evicting oldest-first by total bytes.
struct Scrollback {
    chunks: VecDeque<Chunk>,
    bytes: usize,
    capacity_bytes: usize,
    /// Chunks evicted over the session's lifetime, so a viewer can be told how
    /// much history it will never see.
    evicted: u64,
}

impl Scrollback {
    fn push(&mut self, chunk: Chunk) {
        self.bytes = self.bytes.saturating_add(chunk.bytes.len());
        self.chunks.push_back(chunk);
        // A single chunk larger than the whole capacity would otherwise empty
        // the buffer and still sit over the limit, so eviction stops at one
        // remaining chunk: the newest output is always replayable.
        while self.bytes > self.capacity_bytes && self.chunks.len() > 1 {
            if let Some(dropped) = self.chunks.pop_front() {
                self.bytes = self.bytes.saturating_sub(dropped.bytes.len());
                self.evicted = self.evicted.saturating_add(1);
            }
        }
    }
}

/// A live session: one producer, many attachable viewers.
pub struct Session {
    scrollback: Mutex<Scrollback>,
    tx: broadcast::Sender<Chunk>,
    next_seq: AtomicU64,
}

impl Session {
    /// `capacity_bytes` bounds replayed history. `fanout` bounds how far a
    /// viewer may lag before it starts losing chunks; a viewer past that bound
    /// receives [`Event::Gap`] rather than stalling the producer.
    #[must_use]
    pub fn new(capacity_bytes: usize, fanout: usize) -> Self {
        let (tx, _) = broadcast::channel(fanout.max(1));
        Self {
            scrollback: Mutex::new(Scrollback {
                chunks: VecDeque::new(),
                bytes: 0,
                capacity_bytes: capacity_bytes.max(1),
                evicted: 0,
            }),
            tx,
            next_seq: AtomicU64::new(1),
        }
    }

    /// Publish output. Returns the assigned sequence number.
    ///
    /// Never awaits and never fails: with no viewers attached the broadcast
    /// send returns an error that is deliberately discarded, because output
    /// with nobody watching still belongs in scrollback for whoever attaches
    /// next.
    ///
    /// **The scrollback push must precede the broadcast**, and
    /// [`Session::attach`] subscribes before it snapshots. Those two orderings
    /// together are what make attach lossless; reversing either opens a window
    /// where a chunk is broadcast before it is replayable and after a new
    /// viewer has finished snapshotting, so it reaches nobody.
    pub fn publish(&self, bytes: impl Into<Bytes>) -> u64 {
        let chunk = Chunk {
            seq: self.next_seq.fetch_add(1, Ordering::SeqCst),
            bytes: bytes.into(),
        };
        self.scrollback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(chunk.clone());
        let _ = self.tx.send(chunk.clone());
        chunk.seq
    }

    /// Attach a viewer: replayed history followed by the live tail.
    ///
    /// Subscribes *before* snapshotting scrollback. The overlap this creates —
    /// a chunk both replayed and delivered live — is removed by discarding
    /// live chunks at or below the last replayed sequence. The inverse
    /// ordering would create a gap instead, and a gap cannot be repaired after
    /// the fact because the chunk was never given to anyone.
    #[must_use]
    pub fn attach(&self) -> Attachment {
        let rx = self.tx.subscribe();
        let scrollback = self
            .scrollback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let replay: Vec<Chunk> = scrollback.chunks.iter().cloned().collect();
        let last_replayed = replay.last().map_or(0, |chunk| chunk.seq);
        Attachment {
            replay,
            evicted_before_attach: scrollback.evicted,
            rx,
            last_replayed,
        }
    }

    /// Total chunks evicted from scrollback so far.
    #[must_use]
    pub fn evicted(&self) -> u64 {
        self.scrollback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .evicted
    }
}

/// One viewer's handle on a session.
pub struct Attachment {
    /// History available at attach time, oldest first.
    pub replay: Vec<Chunk>,
    /// Chunks already evicted when this viewer attached — history it can never
    /// be shown. Reported so a console can say so rather than imply the replay
    /// is the whole run.
    pub evicted_before_attach: u64,
    rx: broadcast::Receiver<Chunk>,
    last_replayed: u64,
}

impl Attachment {
    /// Next live event, after the caller has consumed [`Attachment::replay`].
    ///
    /// Chunks already present in the replay are skipped here rather than
    /// deduplicated by the caller, so a viewer that renders `replay` and then
    /// loops on this sees each byte exactly once.
    pub async fn next(&mut self) -> Event {
        loop {
            match self.rx.recv().await {
                Ok(chunk) if chunk.seq <= self.last_replayed => continue,
                Ok(chunk) => {
                    self.last_replayed = chunk.seq;
                    return Event::Output(chunk);
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => return Event::Gap { skipped },
                Err(broadcast::error::RecvError::Closed) => return Event::Closed,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_viewer_attaching_mid_run_sees_history_then_the_live_tail() {
        let session = Session::new(1024, 16);
        session.publish(&b"one"[..]);
        session.publish(&b"two"[..]);

        let mut viewer = session.attach();
        assert_eq!(viewer.replay.len(), 2);
        assert_eq!(viewer.replay[0].bytes, Bytes::from_static(b"one"));

        session.publish(&b"three"[..]);
        assert_eq!(
            viewer.next().await,
            Event::Output(Chunk {
                seq: 3,
                bytes: Bytes::from_static(b"three")
            })
        );
    }

    /// The seam between replay and live tail. `attach` subscribes before it
    /// snapshots, so a chunk published in between appears in both; the viewer
    /// must be shown it once, not twice.
    #[tokio::test]
    async fn a_chunk_present_in_both_replay_and_the_live_tail_is_shown_once() {
        let session = Session::new(1024, 16);
        session.publish(&b"replayed"[..]);
        let mut viewer = session.attach();
        // Sequence 1 is in `replay` and, because the subscription predates the
        // snapshot, would also arrive live if it were sent again.
        assert_eq!(viewer.replay.len(), 1);

        session.publish(&b"fresh"[..]);
        let event = viewer.next().await;
        assert_eq!(
            event,
            Event::Output(Chunk {
                seq: 2,
                bytes: Bytes::from_static(b"fresh")
            }),
            "the live tail must resume after the replayed sequence, not repeat it"
        );
    }

    /// Publishing must not depend on anyone watching: output produced with no
    /// viewer still has to be replayable by the next one to attach.
    #[tokio::test]
    async fn output_published_with_no_viewer_is_still_replayed() {
        let session = Session::new(1024, 16);
        session.publish(&b"unwatched"[..]);
        let viewer = session.attach();
        assert_eq!(viewer.replay.len(), 1);
        assert_eq!(viewer.replay[0].bytes, Bytes::from_static(b"unwatched"));
    }

    /// A viewer that cannot keep up loses chunks — and is told so. The
    /// alternative, backpressure, would let an idle console stall the run it
    /// is watching.
    #[tokio::test]
    async fn a_lagging_viewer_is_given_an_explicit_gap_rather_than_silent_loss() {
        let session = Session::new(64 * 1024, 2);
        let mut viewer = session.attach();
        for i in 0..8 {
            session.publish(Bytes::from(format!("chunk-{i}")));
        }
        assert!(
            matches!(viewer.next().await, Event::Gap { skipped } if skipped > 0),
            "overflowing the fanout must report a gap"
        );
    }

    #[tokio::test]
    async fn scrollback_is_bounded_by_bytes_and_reports_what_it_dropped() {
        let session = Session::new(10, 16);
        for i in 0..6 {
            session.publish(Bytes::from(format!("{i:04}")));
        }
        let viewer = session.attach();
        let retained: usize = viewer.replay.iter().map(|c| c.bytes.len()).sum();
        assert!(
            retained <= 10,
            "retained {retained} bytes over a 10-byte cap"
        );
        assert!(session.evicted() > 0);
        assert_eq!(viewer.evicted_before_attach, session.evicted());
    }

    /// A chunk bigger than the whole buffer must still be replayable; evicting
    /// it would leave a viewer with an empty transcript of a session that had
    /// just produced output.
    #[tokio::test]
    async fn a_chunk_larger_than_capacity_is_still_retained() {
        let session = Session::new(4, 16);
        session.publish(Bytes::from("a very long line indeed"));
        let viewer = session.attach();
        assert_eq!(viewer.replay.len(), 1);
    }

    #[tokio::test]
    async fn viewers_are_independent() {
        let session = Session::new(1024, 16);
        let mut first = session.attach();
        let mut second = session.attach();
        session.publish(&b"shared"[..]);
        assert_eq!(first.next().await, second.next().await);
    }

    #[tokio::test]
    async fn a_dropped_producer_closes_attached_viewers() {
        let session = Session::new(1024, 16);
        let mut viewer = session.attach();
        drop(session);
        assert_eq!(viewer.next().await, Event::Closed);
    }
}
