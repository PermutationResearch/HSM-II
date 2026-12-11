//! Generated transcript checks through the public session and attachment APIs.

use hsm_session_mux::{Bytes, Chunk, Event, Session};
use proptest::prelude::*;
use tokio::runtime::{Builder, Runtime};

fn chunks() -> impl Strategy<Value = Vec<Vec<u8>>> {
    prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..40)
}

fn runtime() -> Runtime {
    Builder::new_current_thread()
        .build()
        .expect("test runtime must initialize")
}

proptest! {
    #[test]
    fn replay_is_the_newest_suffix_and_evictions_account_for_every_chunk(
        payloads in chunks(), capacity in 0usize..128,
    ) {
        let session = Session::new(capacity, 64);
        for payload in &payloads {
            session.publish(Bytes::copy_from_slice(payload));
        }
        let viewer = session.attach();
        // Independent suffix model: retain the longest suffix fitting the budget,
        // except that the newest chunk must survive even when it alone exceeds it.
        let first_retained = (0..payloads.len()).find(|&start| {
            start == payloads.len() - 1
                || payloads[start..].iter().map(Vec::len).sum::<usize>() <= capacity.max(1)
        }).unwrap_or(payloads.len());
        let expected: Vec<Chunk> = payloads.iter().enumerate().skip(first_retained)
            .map(|(index, bytes)| Chunk {
                seq: index as u64 + 1,
                bytes: Bytes::copy_from_slice(bytes),
            }).collect();
        prop_assert_eq!(viewer.replay, expected);
        prop_assert_eq!(viewer.evicted_before_attach, first_retained as u64);
        prop_assert_eq!(session.evicted(), first_retained as u64);
    }

    #[test]
    fn replay_and_live_tail_form_one_complete_transcript(
        payloads in chunks(), attach_at in any::<usize>(),
    ) {
        runtime().block_on(async {
            let session = Session::new(usize::MAX, 64);
            let attach_at = attach_at % (payloads.len() + 1);
            for payload in &payloads[..attach_at] {
                session.publish(Bytes::copy_from_slice(payload));
            }
            let mut viewer = session.attach();
            let mut observed = viewer.replay.clone();
            for payload in &payloads[attach_at..] {
                session.publish(Bytes::copy_from_slice(payload));
            }
            drop(session);
            loop {
                match viewer.next().await {
                    Event::Output(chunk) => observed.push(chunk),
                    Event::Closed => break,
                    Event::Gap { skipped } => panic!("unexpected gap of {skipped} below fanout limit"),
                }
            }
            let expected: Vec<Chunk> = payloads.iter().enumerate().map(|(index, bytes)| Chunk {
                seq: index as u64 + 1,
                bytes: Bytes::copy_from_slice(bytes),
            }).collect();
            assert_eq!(observed, expected, "attach at chunk {attach_at} must neither lose nor duplicate output");
        });
    }

    #[test]
    fn a_lagging_viewer_accounts_for_every_missing_chunk(
        payloads in chunks(), fanout in 0usize..8,
    ) {
        runtime().block_on(async {
            let session = Session::new(usize::MAX, fanout);
            let mut viewer = session.attach();
            for payload in &payloads {
                session.publish(Bytes::copy_from_slice(payload));
            }
            drop(session);
            let mut accounted_for = 0u64;
            loop {
                match viewer.next().await {
                    Event::Gap { skipped } => {
                        assert!(skipped > 0, "a gap must account for actual loss");
                        accounted_for += skipped;
                    }
                    Event::Output(chunk) => {
                        accounted_for += 1;
                        assert_eq!(chunk.seq, accounted_for, "a sequence gap must be reported before output");
                        assert_eq!(chunk.bytes.as_ref(), payloads[accounted_for as usize - 1]);
                    }
                    Event::Closed => break,
                }
            }
            assert_eq!(accounted_for as usize, payloads.len(), "no output may silently disappear");
        });
    }
}
