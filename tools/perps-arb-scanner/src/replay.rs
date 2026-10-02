//! Record/replay of chain reads, so a recorded run can be re-executed through the
//! exact same loaders, quote math and route finder (the replay *is* the backtest).
//!
//! Recording: every `getMultipleAccounts` response becomes an `AccountBatch` event.
//! Account bytes are stored only when they changed since that key's previous
//! record in this run, which keeps busy pools affordable on disk.
//!
//! Replay: responses are served back in recorded order, matched by requested keys,
//! and each recorded tick is re-run. `TickEnd.digest` fingerprints every pool quote
//! the live tick computed; replay recomputes it, so `--verify` proves the replayed
//! state equals the live state tick by tick.

use crate::{
    radar::Radar,
    solana_atomic::{self, PairRuntime, ReplayLaneConfig},
    wal::{AccountRecord, EventBody, Sequencer, WalReader},
};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use solana_sdk::{account::Account, pubkey::Pubkey};
use std::{
    collections::{hash_map::DefaultHasher, HashMap, VecDeque},
    hash::{Hash, Hasher},
    path::Path,
    sync::{Arc, Mutex},
};

pub struct AccountRecorder {
    sequencer: Sequencer,
    last_hash: Mutex<HashMap<Pubkey, u64>>,
}

impl AccountRecorder {
    pub fn new(sequencer: Sequencer) -> Self {
        Self {
            sequencer,
            last_hash: Mutex::new(HashMap::new()),
        }
    }

    pub fn record(&self, slot: u64, keys: &[Pubkey], accounts: &[Option<Account>]) {
        // Held across `sequencer.record` so the WAL order matches the change tracking.
        let mut last = self
            .last_hash
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let records = keys
            .iter()
            .zip(accounts)
            .map(|(key, account)| match account {
                None => {
                    last.remove(key);
                    AccountRecord::Missing
                }
                Some(account) => {
                    let hash = account_hash(account);
                    if last.insert(*key, hash) == Some(hash) {
                        AccountRecord::Unchanged
                    } else {
                        AccountRecord::Data {
                            owner: account.owner.to_bytes(),
                            lamports: account.lamports,
                            executable: account.executable,
                            rent_epoch: account.rent_epoch,
                            data: account.data.clone(),
                        }
                    }
                }
            })
            .collect();
        self.sequencer.record(
            "solana_rpc",
            slot,
            EventBody::AccountBatch {
                keys: keys.iter().map(|key| key.to_bytes()).collect(),
                accounts: records,
            },
        );
    }
}

fn account_hash(account: &Account) -> u64 {
    let mut hasher = DefaultHasher::new();
    account.owner.hash(&mut hasher);
    account.lamports.hash(&mut hasher);
    account.executable.hash(&mut hasher);
    account.rent_epoch.hash(&mut hasher);
    account.data.hash(&mut hasher);
    hasher.finish()
}

type Response = (Vec<Pubkey>, u64, Vec<Option<Account>>);

/// Recorded responses for one tick, served to requests with the same key list.
pub struct RecordedResponses {
    queue: Mutex<VecDeque<Response>>,
}

impl RecordedResponses {
    pub(crate) fn new(responses: Vec<Response>) -> Self {
        Self {
            queue: Mutex::new(responses.into()),
        }
    }

    pub fn take(&self, keys: &[Pubkey]) -> Result<(u64, Vec<Option<Account>>)> {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(index) = queue
            .iter()
            .position(|(recorded, _, _)| recorded.as_slice() == keys)
        else {
            bail!(
                "replay divergence: no recorded response for a {}-key request",
                keys.len()
            );
        };
        let (_, slot, accounts) = queue.remove(index).expect("index from position");
        Ok((slot, accounts))
    }
}

#[derive(Debug, Default, Serialize)]
pub struct ReplaySummary {
    pub events: u64,
    pub ticks: u64,
    pub digest_matches: u64,
    pub digest_mismatches: u64,
    pub gaps: u64,
    pub torn_tail: bool,
    pub signals: u64,
    pub first_mismatch: Option<String>,
}

/// Re-runs every recorded `solana_atomic` tick in `wal_dir`, publishing the
/// replayed signals to `radar` and comparing each tick's quote digest.
pub async fn replay_atomic(wal_dir: &Path, radar: Arc<Radar>) -> Result<ReplaySummary> {
    let mut reader = WalReader::open(wal_dir)?;
    let mut summary = ReplaySummary::default();
    let mut accounts: HashMap<[u8; 32], Account> = HashMap::new();
    let mut lane: Option<(Vec<PairRuntime>, solana_atomic::PolicyConfig)> = None;
    let mut pending: Vec<Response> = Vec::new();
    let mut last_emitted = HashMap::new();
    while let Some(event) = reader.next_event()? {
        summary.events += 1;
        match event.body {
            EventBody::LaneConfig {
                lane: name,
                config_json,
            } if name == solana_atomic::LANE => {
                let config: ReplayLaneConfig =
                    serde_json::from_str(&config_json).context("decoding recorded lane config")?;
                lane = Some(config.into_runtime()?);
            }
            EventBody::AccountBatch {
                keys,
                accounts: records,
            } => {
                let batch = keys
                    .iter()
                    .zip(records)
                    .map(|(key, record)| {
                        restore_account(&mut accounts, key, record, event.global_seq)
                    })
                    .collect::<Result<Vec<_>>>()?;
                pending.push((
                    keys.iter()
                        .map(|key| Pubkey::new_from_array(*key))
                        .collect(),
                    event.source_seq,
                    batch,
                ));
            }
            EventBody::TickStart { .. } => pending.clear(),
            EventBody::TickEnd {
                lane: name,
                key,
                digest,
                ..
            } if name == solana_atomic::LANE => {
                let Some((pairs, policy)) = &lane else {
                    bail!("tick before the lane configuration was recorded");
                };
                let Some(pair) = pairs.iter().find(|pair| pair.name() == key) else {
                    bail!("tick for unknown pair {key}");
                };
                summary.ticks += 1;
                let responses = Arc::new(RecordedResponses::new(std::mem::take(&mut pending)));
                let rpc = crate::meteora::RpcClient::replaying(responses)?;
                let before = radar.published_count();
                let outcome = solana_atomic::scan_pair(
                    &rpc,
                    pair,
                    policy,
                    &radar,
                    &mut last_emitted,
                    None,
                    event.recv_ts_ns / 1_000_000,
                )
                .await?;
                summary.signals += radar.published_count() - before;
                if outcome.digest == digest {
                    summary.digest_matches += 1;
                } else {
                    summary.digest_mismatches += 1;
                    summary
                        .first_mismatch
                        .get_or_insert_with(|| format!("seq {} pair {key}", event.global_seq));
                }
            }
            EventBody::Gap { dropped } => summary.gaps += dropped,
            _ => {}
        }
    }
    summary.torn_tail = reader.torn_tail;
    Ok(summary)
}

/// Applies one recorded account to the running state and returns its full value.
pub(crate) fn restore_account(
    accounts: &mut HashMap<[u8; 32], Account>,
    key: &[u8; 32],
    record: AccountRecord,
    global_seq: u64,
) -> Result<Option<Account>> {
    Ok(match record {
        AccountRecord::Missing => {
            accounts.remove(key);
            None
        }
        AccountRecord::Unchanged => Some(accounts.get(key).cloned().with_context(|| {
            format!("seq {global_seq}: unchanged account never recorded (log starts mid-run?)")
        })?),
        AccountRecord::Data {
            owner,
            lamports,
            executable,
            rent_epoch,
            data,
        } => {
            let account = Account {
                lamports,
                data,
                owner: Pubkey::new_from_array(owner),
                executable,
                rent_epoch,
            };
            accounts.insert(*key, account.clone());
            Some(account)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> Account {
        Account {
            lamports: 1,
            data: vec![byte; 4],
            owner: Pubkey::new_unique(),
            executable: false,
            rent_epoch: 0,
        }
    }

    #[test]
    fn responses_are_matched_by_key_list_in_recorded_order() {
        let (a, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let responses = RecordedResponses::new(vec![
            (vec![a], 10, vec![Some(account(1))]),
            (vec![a, b], 11, vec![Some(account(2)), None]),
            (vec![a], 12, vec![Some(account(3))]),
        ]);
        assert_eq!(
            responses.take(&[a, b]).unwrap().0,
            11,
            "matched by key list, not position"
        );
        assert_eq!(
            responses.take(&[a]).unwrap().0,
            10,
            "earliest matching response first"
        );
        assert_eq!(responses.take(&[a]).unwrap().0, 12);
        assert!(
            responses.take(&[a]).is_err(),
            "a request the live run never made is a divergence"
        );
    }
}
