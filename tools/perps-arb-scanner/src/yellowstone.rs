//! Yellowstone gRPC (Geyser) account streaming.
//!
//! [`AccountStream`] keeps a local cache of every account the loaders have asked
//! for, fed by one bidirectional `geyser.Geyser/Subscribe` stream at `processed`
//! commitment. Loaders read it through `RpcClient::streaming`, so a scan costs no
//! network once its keys are cached.
//!
//! Cache rules:
//! - An entry is only replaced by a strictly newer [`Version`]: slot first, then
//!   connection epoch (write versions from different connections, possibly to
//!   different validators, are not comparable), then write version.
//! - A key is *live* when the current connection is healthy (a processed-slot
//!   notification within [`STALL_AFTER`]) and the key's value was confirmed on
//!   this connection: by a stream update, or by an HTTP read made after the key
//!   was already part of this connection's subscription.
//! - Keys that are not live (never seen, or not confirmed since a reconnect or
//!   stall) are read once over HTTP `getMultipleAccounts`, merged under the same
//!   ordering rule, and added to the live subscription.
//!
//! Snapshot slot (see [`AccountStream::snapshot`]): the lowest slot through which
//! every returned account is known to be current. For a live key that is the
//! stream head (latest processed slot seen), because an unchanged account on a
//! healthy subscription is current, not old. For an HTTP-read key it is that
//! read's context slot. A stalled or disconnected stream therefore never claims
//! a fresh slot: its keys fall back to HTTP reads with their real slots.
//!
//! The Subscribe messages are mirrored by hand from the official
//! `yellowstone-grpc-proto` `geyser.proto` (field tags verified against v8.0.0);
//! unknown fields and update kinds we do not subscribe to are skipped by prost.

use crate::meteora::{AccountBatch, RpcClient};
use anyhow::{bail, ensure, Context, Result};
use futures_util::future::BoxFuture;
use solana_sdk::{account::Account, pubkey::Pubkey};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, mpsc};

pub const GRPC_URL_ENV: &str = "SOLANA_GRPC_URL";
pub const GRPC_TOKEN_ENV: &str = "SOLANA_GRPC_TOKEN";

/// Without a processed-slot notification for this long the stream is not live.
pub const STALL_AFTER: Duration = Duration::from_secs(2);
const MAX_MESSAGE_BYTES: usize = 64 << 20;
const FILTER_NAME: &str = "perps_arb_scanner";
const MIN_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A connection that stayed up this long resets the reconnect backoff.
const HEALTHY_CONNECTION: Duration = Duration::from_secs(60);
const CHANGE_FEED_CAPACITY: usize = 16_384;

/// Messages from `geyser.proto` (package `geyser`) used by the Subscribe call.
pub mod proto {
    use std::collections::HashMap;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
    #[repr(i32)]
    pub enum CommitmentLevel {
        Processed = 0,
        Confirmed = 1,
        Finalized = 2,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeRequest {
        #[prost(map = "string, message", tag = "1")]
        pub accounts: HashMap<String, SubscribeRequestFilterAccounts>,
        #[prost(map = "string, message", tag = "2")]
        pub slots: HashMap<String, SubscribeRequestFilterSlots>,
        #[prost(enumeration = "CommitmentLevel", optional, tag = "6")]
        pub commitment: Option<i32>,
        #[prost(message, optional, tag = "9")]
        pub ping: Option<SubscribeRequestPing>,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeRequestFilterAccounts {
        #[prost(string, repeated, tag = "2")]
        pub account: Vec<String>,
        #[prost(string, repeated, tag = "3")]
        pub owner: Vec<String>,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeRequestFilterSlots {
        #[prost(bool, optional, tag = "1")]
        pub filter_by_commitment: Option<bool>,
        #[prost(bool, optional, tag = "2")]
        pub interslot_updates: Option<bool>,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeRequestPing {
        #[prost(int32, tag = "1")]
        pub id: i32,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdate {
        #[prost(string, repeated, tag = "1")]
        pub filters: Vec<String>,
        #[prost(oneof = "subscribe_update::UpdateOneof", tags = "2, 3, 6, 9")]
        pub update_oneof: Option<subscribe_update::UpdateOneof>,
    }

    pub mod subscribe_update {
        #[derive(Clone, PartialEq, ::prost::Oneof)]
        pub enum UpdateOneof {
            #[prost(message, tag = "2")]
            Account(super::SubscribeUpdateAccount),
            #[prost(message, tag = "3")]
            Slot(super::SubscribeUpdateSlot),
            #[prost(message, tag = "6")]
            Ping(super::SubscribeUpdatePing),
            #[prost(message, tag = "9")]
            Pong(super::SubscribeUpdatePong),
        }
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdateAccount {
        #[prost(message, optional, tag = "1")]
        pub account: Option<SubscribeUpdateAccountInfo>,
        #[prost(uint64, tag = "2")]
        pub slot: u64,
        #[prost(bool, tag = "3")]
        pub is_startup: bool,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdateAccountInfo {
        #[prost(bytes = "vec", tag = "1")]
        pub pubkey: Vec<u8>,
        #[prost(uint64, tag = "2")]
        pub lamports: u64,
        #[prost(bytes = "vec", tag = "3")]
        pub owner: Vec<u8>,
        #[prost(bool, tag = "4")]
        pub executable: bool,
        #[prost(uint64, tag = "5")]
        pub rent_epoch: u64,
        #[prost(bytes = "vec", tag = "6")]
        pub data: Vec<u8>,
        #[prost(uint64, tag = "7")]
        pub write_version: u64,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdateSlot {
        #[prost(uint64, tag = "1")]
        pub slot: u64,
        #[prost(uint64, optional, tag = "2")]
        pub parent: Option<u64>,
        #[prost(int32, tag = "3")]
        pub status: i32,
    }

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdatePing {}

    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct SubscribeUpdatePong {
        #[prost(int32, tag = "1")]
        pub id: i32,
    }
}

/// Reads accounts that are not live in the cache. Production uses HTTP
/// `getMultipleAccounts`; tests use a fake.
pub(crate) trait AccountFetcher: Send + Sync + 'static {
    fn fetch<'a>(&'a self, keys: &'a [Pubkey]) -> BoxFuture<'a, Result<AccountBatch>>;
}

impl AccountFetcher for RpcClient {
    /// Any number of keys, in 100-key requests; the batch slot is the lowest one.
    fn fetch<'a>(&'a self, keys: &'a [Pubkey]) -> BoxFuture<'a, Result<AccountBatch>> {
        Box::pin(async move {
            let mut slot = u64::MAX;
            let mut accounts = Vec::with_capacity(keys.len());
            for chunk in keys.chunks(100) {
                let batch = self.get_multiple_accounts(chunk, None).await?;
                slot = slot.min(batch.slot);
                accounts.extend(batch.accounts);
            }
            Ok(AccountBatch { slot, accounts })
        })
    }
}

/// Cache ordering key. Derived `Ord` compares fields in declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    slot: u64,
    epoch: u64,
    /// 0 for HTTP reads, so a same-slot stream write on the same connection wins.
    write_version: u64,
}

struct Entry {
    version: Version,
    /// `None`: the account does not exist (HTTP null, or closed on the stream).
    account: Option<Account>,
    /// Connection epoch on which this value was confirmed current.
    live_epoch: Option<u64>,
}

/// One cached account changed on the stream.
#[derive(Debug, Clone)]
pub struct AccountChange {
    pub key: Pubkey,
    /// When the update message was received, before it was applied.
    pub received_at: Instant,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StreamStatus {
    pub connected: bool,
    pub live: bool,
    pub head_slot: u64,
    pub epoch: u64,
    pub tracked_keys: usize,
    pub http_reads: u64,
}

#[derive(Default)]
struct State {
    entries: HashMap<Pubkey, Entry>,
    /// Every key ever requested; the subscription always carries the full set.
    tracked: BTreeSet<Pubkey>,
    /// Incremented on every new connection.
    epoch: u64,
    connected: bool,
    subscription: Option<mpsc::UnboundedSender<proto::SubscribeRequest>>,
    /// Latest processed slot notified on the current connection.
    head: u64,
    last_slot_at: Option<Instant>,
    http_reads: u64,
}

impl State {
    fn live(&self, now: Instant) -> bool {
        self.connected
            && self
                .last_slot_at
                .is_some_and(|at| now.saturating_duration_since(at) < STALL_AFTER)
    }

    fn key_live(&self, key: &Pubkey, now: Instant) -> bool {
        self.live(now)
            && self
                .entries
                .get(key)
                .is_some_and(|entry| entry.live_epoch == Some(self.epoch))
    }

    /// Stores `account` if `version` is newer. Returns whether the account's
    /// content changed. `live_epoch` (if any) marks the key confirmed either way.
    fn merge(
        &mut self,
        key: Pubkey,
        version: Version,
        account: Option<Account>,
        live_epoch: Option<u64>,
    ) -> bool {
        match self.entries.get_mut(&key) {
            Some(entry) => {
                if live_epoch.is_some() {
                    entry.live_epoch = live_epoch;
                }
                if version <= entry.version {
                    return false;
                }
                entry.version = version;
                let changed = entry.account != account;
                entry.account = account;
                changed
            }
            None => {
                self.entries.insert(
                    key,
                    Entry {
                        version,
                        account,
                        live_epoch,
                    },
                );
                true
            }
        }
    }

    fn request(&self, ping: bool) -> proto::SubscribeRequest {
        let mut request = proto::SubscribeRequest {
            commitment: Some(proto::CommitmentLevel::Processed as i32),
            ping: ping.then_some(proto::SubscribeRequestPing { id: 1 }),
            ..Default::default()
        };
        // An accounts filter with no accounts and no owners matches every
        // account on the chain, so it is only sent once there is a key.
        if !self.tracked.is_empty() {
            request.accounts.insert(
                FILTER_NAME.to_owned(),
                proto::SubscribeRequestFilterAccounts {
                    account: self.tracked.iter().map(ToString::to_string).collect(),
                    owner: Vec::new(),
                },
            );
        }
        request.slots.insert(
            FILTER_NAME.to_owned(),
            proto::SubscribeRequestFilterSlots {
                filter_by_commitment: Some(true),
                interslot_updates: Some(false),
            },
        );
        request
    }

    /// Sends the full filter set on the current connection (Yellowstone replaces
    /// the previous filters with each request on the stream).
    fn send_request(&self, ping: bool) {
        if let Some(subscription) = &self.subscription {
            let _ = subscription.send(self.request(ping));
        }
    }
}

pub struct AccountStream {
    state: Mutex<State>,
    fetcher: Arc<dyn AccountFetcher>,
    changes: broadcast::Sender<AccountChange>,
}

#[derive(Clone)]
pub struct StreamConfig {
    pub url: String,
    pub x_token: Option<String>,
}

impl AccountStream {
    pub(crate) fn new(fetcher: Arc<dyn AccountFetcher>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            fetcher,
            changes: broadcast::channel(CHANGE_FEED_CAPACITY).0,
        })
    }

    /// Starts the connection task (reconnecting forever) and returns the cache.
    pub(crate) fn spawn(config: StreamConfig, fetcher: Arc<dyn AccountFetcher>) -> Arc<Self> {
        let stream = Self::new(fetcher);
        tokio::spawn(connection_loop(stream.clone(), config));
        stream
    }

    /// Account content changes observed on the stream.
    pub fn changes(&self) -> broadcast::Receiver<AccountChange> {
        self.changes.subscribe()
    }

    pub fn status(&self) -> StreamStatus {
        let state = self.lock();
        StreamStatus {
            connected: state.connected,
            live: state.live(Instant::now()),
            head_slot: state.head,
            epoch: state.epoch,
            tracked_keys: state.tracked.len(),
            http_reads: state.http_reads,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Returns `keys` in order, from the cache when live, reading and seeding the
    /// rest over HTTP. `slot` is the lowest slot through which every returned
    /// account is known current (see the module docs).
    pub(crate) async fn snapshot(
        &self,
        keys: &[Pubkey],
        min_context_slot: Option<u64>,
    ) -> Result<AccountBatch> {
        let (missing, registered_epoch) = {
            let mut state = self.lock();
            let now = Instant::now();
            let mut seen = std::collections::HashSet::new();
            let missing: Vec<Pubkey> = keys
                .iter()
                .filter(|key| !state.key_live(key, now) && seen.insert(**key))
                .copied()
                .collect();
            let mut added = false;
            for key in &missing {
                added |= state.tracked.insert(*key);
            }
            // Subscribe before reading over HTTP, so no write after the read is missed.
            if added {
                state.send_request(false);
            }
            (missing, state.connected.then_some(state.epoch))
        };

        let mut read_slot = None;
        if !missing.is_empty() {
            let batch = self.fetcher.fetch(&missing).await?;
            ensure!(
                batch.accounts.len() == missing.len(),
                "account fetch returned {} accounts for {} keys",
                batch.accounts.len(),
                missing.len()
            );
            let mut state = self.lock();
            state.http_reads += 1;
            let confirmed =
                registered_epoch.filter(|epoch| *epoch == state.epoch && state.connected);
            let version = Version {
                slot: batch.slot,
                epoch: state.epoch,
                write_version: 0,
            };
            for (key, account) in missing.iter().zip(batch.accounts) {
                state.merge(*key, version, account, confirmed);
            }
            read_slot = Some(batch.slot);
        }

        let state = self.lock();
        let now = Instant::now();
        let mut slot = u64::MAX;
        let mut accounts = Vec::with_capacity(keys.len());
        for key in keys {
            let entry = state
                .entries
                .get(key)
                .context("account read did not seed the stream cache")?;
            // Not live: current as of the HTTP read (or, if the stream stalled
            // after the read began, only as of its own last write).
            let through = if state.key_live(key, now) {
                state.head
            } else {
                read_slot.unwrap_or(entry.version.slot)
            };
            slot = slot.min(through.max(entry.version.slot));
            accounts.push(entry.account.clone());
        }
        if let Some(min_slot) = min_context_slot {
            ensure!(
                slot >= min_slot,
                "stream snapshot slot {slot} is below minContextSlot {min_slot}"
            );
        }
        Ok(AccountBatch { slot, accounts })
    }

    /// A new connection: bump the epoch (nothing is live until confirmed on it)
    /// and queue the full subscription.
    fn connection_opened(
        &self,
        subscription: mpsc::UnboundedSender<proto::SubscribeRequest>,
    ) -> u64 {
        let mut state = self.lock();
        state.epoch += 1;
        state.connected = true;
        state.head = 0;
        state.last_slot_at = None;
        state.subscription = Some(subscription);
        state.send_request(false);
        state.epoch
    }

    fn connection_closed(&self) {
        let mut state = self.lock();
        state.connected = false;
        state.subscription = None;
        state.last_slot_at = None;
    }

    fn apply_slot(&self, epoch: u64, slot: u64, received_at: Instant) {
        let mut state = self.lock();
        if state.epoch != epoch {
            return;
        }
        state.head = state.head.max(slot);
        state.last_slot_at = Some(received_at);
    }

    /// Returns whether the cached content changed (and a change was published).
    fn apply_account(
        &self,
        epoch: u64,
        key: Pubkey,
        slot: u64,
        write_version: u64,
        account: Option<Account>,
        received_at: Instant,
    ) -> bool {
        let changed = {
            let mut state = self.lock();
            if state.epoch != epoch {
                return false;
            }
            let version = Version {
                slot,
                epoch,
                write_version,
            };
            state.merge(key, version, account, Some(epoch))
        };
        if changed {
            let _ = self.changes.send(AccountChange { key, received_at });
        }
        changed
    }

    fn apply_update(&self, epoch: u64, update: proto::SubscribeUpdate, received_at: Instant) {
        use proto::subscribe_update::UpdateOneof;
        match update.update_oneof {
            Some(UpdateOneof::Account(update)) => {
                let Some(info) = update.account else { return };
                let (Ok(key), Ok(owner)) = (
                    Pubkey::try_from(info.pubkey.as_slice()),
                    Pubkey::try_from(info.owner.as_slice()),
                ) else {
                    return;
                };
                // A closed account streams with zero lamports; RPC reports it as null.
                let account = (info.lamports > 0).then_some(Account {
                    lamports: info.lamports,
                    data: info.data,
                    owner,
                    executable: info.executable,
                    rent_epoch: info.rent_epoch,
                });
                self.apply_account(
                    epoch,
                    key,
                    update.slot,
                    info.write_version,
                    account,
                    received_at,
                );
            }
            Some(UpdateOneof::Slot(update)) => self.apply_slot(epoch, update.slot, received_at),
            // Answer server pings so load balancers keep the stream open. The
            // reply carries the full filter set, so it can never narrow it.
            Some(UpdateOneof::Ping(_)) => self.lock().send_request(true),
            Some(UpdateOneof::Pong(_)) | None => {}
        }
    }

    async fn run_connection(&self, config: &StreamConfig) -> Result<()> {
        use tonic::transport::{ClientTlsConfig, Endpoint};
        // Errors never echo the URL: some providers put the credential in it.
        let mut endpoint = Endpoint::from_shared(config.url.clone())
            .context("SOLANA_GRPC_URL is not a valid URI")?
            .connect_timeout(Duration::from_secs(10))
            .tcp_nodelay(true)
            .http2_keep_alive_interval(Duration::from_secs(15))
            .keep_alive_timeout(Duration::from_secs(10))
            .keep_alive_while_idle(true);
        if config.url.starts_with("https://") {
            endpoint = endpoint
                .tls_config(ClientTlsConfig::new().with_webpki_roots())
                .context("configuring TLS")?;
        }
        let channel = endpoint
            .connect()
            .await
            .context("connecting to the Yellowstone endpoint")?;
        let mut grpc =
            tonic::client::Grpc::new(channel).max_decoding_message_size(MAX_MESSAGE_BYTES);
        grpc.ready()
            .await
            .context("Yellowstone channel not ready")?;

        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut request = tonic::Request::new(futures_util::stream::poll_fn(move |cx| {
            receiver.poll_recv(cx)
        }));
        if let Some(token) = &config.x_token {
            let value = token
                .parse::<tonic::metadata::AsciiMetadataValue>()
                .map_err(|_| anyhow::anyhow!("SOLANA_GRPC_TOKEN is not valid ASCII metadata"))?;
            request.metadata_mut().insert("x-token", value);
        }
        let epoch = self.connection_opened(sender);
        let path = tonic::codegen::http::uri::PathAndQuery::from_static("/geyser.Geyser/Subscribe");
        let codec =
            tonic::codec::ProstCodec::<proto::SubscribeRequest, proto::SubscribeUpdate>::default();
        let mut updates = grpc
            .streaming(request, path, codec)
            .await
            .map_err(|status| anyhow::anyhow!("Yellowstone Subscribe rejected: {}", status.code()))?
            .into_inner();
        eprintln!("Yellowstone stream connected (epoch {epoch})");
        loop {
            match updates.message().await {
                Ok(Some(update)) => self.apply_update(epoch, update, Instant::now()),
                Ok(None) => return Ok(()),
                Err(status) => bail!(
                    "Yellowstone stream error: {} {}",
                    status.code(),
                    status.message()
                ),
            }
        }
    }
}

async fn connection_loop(stream: Arc<AccountStream>, config: StreamConfig) {
    let mut backoff = MIN_BACKOFF;
    loop {
        let started = Instant::now();
        let result = stream.run_connection(&config).await;
        stream.connection_closed();
        match result {
            Ok(()) => eprintln!("Yellowstone stream ended; reconnecting"),
            Err(error) => eprintln!("Yellowstone stream down: {error:#}"),
        }
        if started.elapsed() >= HEALTHY_CONNECTION {
            backoff = MIN_BACKOFF;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn account(byte: u8) -> Account {
        Account {
            lamports: 1_000,
            data: vec![byte; 8],
            owner: Pubkey::new_from_array([7; 32]),
            executable: false,
            rent_epoch: 0,
        }
    }

    /// Serves `account(fill)` for every key at `slot` and counts calls and keys.
    struct FakeFetcher {
        slot: AtomicU64,
        fill: u8,
        calls: AtomicU64,
        keys_read: Mutex<Vec<Pubkey>>,
    }

    impl FakeFetcher {
        fn new(slot: u64, fill: u8) -> Arc<Self> {
            Arc::new(Self {
                slot: AtomicU64::new(slot),
                fill,
                calls: AtomicU64::new(0),
                keys_read: Mutex::new(Vec::new()),
            })
        }
    }

    impl AccountFetcher for FakeFetcher {
        fn fetch<'a>(&'a self, keys: &'a [Pubkey]) -> BoxFuture<'a, Result<AccountBatch>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.keys_read.lock().unwrap().extend_from_slice(keys);
            let batch = AccountBatch {
                slot: self.slot.load(Ordering::SeqCst),
                accounts: keys.iter().map(|_| Some(account(self.fill))).collect(),
            };
            Box::pin(async move { Ok(batch) })
        }
    }

    /// A stream with an open (in-memory) connection that has seen processed slot `head`.
    fn connected(
        fetcher: Arc<FakeFetcher>,
        head: u64,
    ) -> (
        Arc<AccountStream>,
        u64,
        mpsc::UnboundedReceiver<proto::SubscribeRequest>,
    ) {
        let stream = AccountStream::new(fetcher);
        let (sender, receiver) = mpsc::unbounded_channel();
        let epoch = stream.connection_opened(sender);
        stream.apply_slot(epoch, head, Instant::now());
        (stream, epoch, receiver)
    }

    fn cached(stream: &AccountStream, key: &Pubkey) -> Option<Account> {
        stream.lock().entries[key].account.clone()
    }

    #[test]
    fn older_slot_or_write_version_never_overwrites_newer() {
        let (stream, epoch, _requests) = connected(FakeFetcher::new(0, 0), 100);
        let key = Pubkey::new_unique();
        let now = Instant::now();
        assert!(stream.apply_account(epoch, key, 100, 50, Some(account(1)), now));
        assert!(
            !stream.apply_account(epoch, key, 99, 900, Some(account(2)), now),
            "older slot must lose even with a higher write version"
        );
        assert!(
            !stream.apply_account(epoch, key, 100, 49, Some(account(3)), now),
            "same slot, older write version must lose"
        );
        assert_eq!(cached(&stream, &key), Some(account(1)));
        assert!(stream.apply_account(epoch, key, 100, 51, Some(account(4)), now));
        assert_eq!(cached(&stream, &key), Some(account(4)));
        assert!(stream.apply_account(epoch, key, 101, 1, None, now));
        assert_eq!(
            cached(&stream, &key),
            None,
            "closed account becomes missing"
        );
    }

    #[test]
    fn same_slot_write_from_a_newer_connection_wins_regardless_of_write_version() {
        let stream = AccountStream::new(FakeFetcher::new(0, 0));
        let key = Pubkey::new_unique();
        let now = Instant::now();
        let first = stream.connection_opened(mpsc::unbounded_channel().0);
        assert!(stream.apply_account(first, key, 100, 900, Some(account(1)), now));
        stream.connection_closed();
        let second = stream.connection_opened(mpsc::unbounded_channel().0);
        assert!(
            stream.apply_account(second, key, 100, 5, Some(account(2)), now),
            "write versions from different connections are not comparable"
        );
        assert!(
            !stream.apply_account(first, key, 200, 1, Some(account(3)), now),
            "messages from a closed connection are ignored"
        );
        assert_eq!(cached(&stream, &key), Some(account(2)));
    }

    #[tokio::test]
    async fn live_snapshot_slot_is_the_stream_head_not_the_last_write() {
        let fetcher = FakeFetcher::new(90, 0);
        let (stream, epoch, _requests) = connected(fetcher.clone(), 100);
        let (quiet, busy) = (Pubkey::new_unique(), Pubkey::new_unique());
        let now = Instant::now();
        stream.apply_account(epoch, quiet, 40, 1, Some(account(1)), now);
        stream.apply_account(epoch, busy, 100, 2, Some(account(2)), now);
        stream.apply_slot(epoch, 110, now);
        let batch = stream.snapshot(&[quiet, busy], None).await.unwrap();
        assert_eq!(
            batch.slot, 110,
            "an unchanged account on a live subscription is current at the head"
        );
        assert_eq!(batch.accounts, vec![Some(account(1)), Some(account(2))]);
        assert_eq!(
            fetcher.calls.load(Ordering::SeqCst),
            0,
            "zero network when live"
        );
    }

    #[tokio::test]
    async fn stalled_or_reconnected_stream_reads_over_http_with_the_real_slot() {
        let fetcher = FakeFetcher::new(95, 9);
        let (stream, epoch, _requests) = connected(fetcher.clone(), 100);
        let key = Pubkey::new_unique();
        stream.apply_account(epoch, key, 100, 1, Some(account(1)), Instant::now());

        // No processed slot for longer than STALL_AFTER: not live.
        stream.apply_slot(epoch, 105, Instant::now() - STALL_AFTER * 2);
        let batch = stream.snapshot(&[key], None).await.unwrap();
        assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            batch.slot, 100,
            "stale stream claims no head slot; the newer cached write (100) beats the HTTP read (95)"
        );
        assert_eq!(batch.accounts, vec![Some(account(1))]);

        // Reconnect: live again, but the key is stale until confirmed on the new epoch.
        stream.connection_closed();
        let epoch = stream.connection_opened(mpsc::unbounded_channel().0);
        stream.apply_slot(epoch, 130, Instant::now());
        fetcher.slot.store(129, Ordering::SeqCst);
        let batch = stream.snapshot(&[key], None).await.unwrap();
        assert_eq!(
            fetcher.calls.load(Ordering::SeqCst),
            2,
            "stale key re-read after reconnect"
        );
        assert_eq!(batch.accounts, vec![Some(account(9))]);
        assert_eq!(
            batch.slot, 130,
            "read after the key was subscribed on this connection: live at the head"
        );
        stream.snapshot(&[key], None).await.unwrap();
        assert_eq!(
            fetcher.calls.load(Ordering::SeqCst),
            2,
            "confirmed on the new epoch"
        );
    }

    #[tokio::test]
    async fn unknown_keys_are_read_once_and_added_to_the_subscription_first() {
        let fetcher = FakeFetcher::new(100, 5);
        let (stream, epoch, mut requests) = connected(fetcher.clone(), 100);
        let initial = requests.try_recv().expect("subscription sent on connect");
        assert!(
            initial.accounts.is_empty(),
            "an empty accounts filter would subscribe to every account"
        );
        let (a, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let batch = stream.snapshot(&[a, b, a], None).await.unwrap();
        assert_eq!(batch.accounts.len(), 3);
        assert_eq!(
            *fetcher.keys_read.lock().unwrap(),
            vec![a, b],
            "each unknown key read once"
        );
        let update = requests
            .try_recv()
            .expect("subscription updated with the new keys");
        let mut subscribed = update.accounts[FILTER_NAME].account.clone();
        subscribed.sort();
        let mut expected = vec![a.to_string(), b.to_string()];
        expected.sort();
        assert_eq!(subscribed, expected);
        assert_eq!(
            update.commitment,
            Some(proto::CommitmentLevel::Processed as i32)
        );

        stream.snapshot(&[b, a], None).await.unwrap();
        assert_eq!(
            fetcher.calls.load(Ordering::SeqCst),
            1,
            "seeded keys are served from cache"
        );
        assert!(
            requests.try_recv().is_err(),
            "no resubscribe for known keys"
        );

        // A later stream write replaces the seeded value and is published.
        let mut changes = stream.changes();
        assert!(stream.apply_account(epoch, a, 101, 1, Some(account(6)), Instant::now()));
        assert_eq!(changes.try_recv().unwrap().key, a);
        assert_eq!(cached(&stream, &a), Some(account(6)));
    }

    #[tokio::test]
    async fn keys_read_while_disconnected_are_never_served_as_live() {
        let fetcher = FakeFetcher::new(100, 1);
        let stream = AccountStream::new(fetcher.clone());
        let key = Pubkey::new_unique();
        stream.snapshot(&[key], None).await.unwrap();
        stream.snapshot(&[key], None).await.unwrap();
        assert_eq!(
            fetcher.calls.load(Ordering::SeqCst),
            2,
            "HTTP fallback every read"
        );
        let mut requests = {
            let (sender, receiver) = mpsc::unbounded_channel();
            stream.connection_opened(sender);
            receiver
        };
        let request = requests.try_recv().unwrap();
        assert_eq!(
            request.accounts[FILTER_NAME].account,
            vec![key.to_string()],
            "keys requested while down are subscribed on connect"
        );
    }

    #[tokio::test]
    async fn streamed_batches_are_recorded_so_replay_returns_them_exactly() {
        use crate::{replay, wal};
        let dir = std::env::temp_dir().join(format!(
            "ys-record-{}-{}",
            std::process::id(),
            wal::now_ns()
        ));
        let (sink, events) = std::sync::mpsc::sync_channel(64);
        let sequencer = wal::Sequencer::start(&dir, 1 << 20, 64, Some(sink)).unwrap();
        let (stream, epoch, _requests) = connected(FakeFetcher::new(100, 3), 100);
        let (a, closed, unknown) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );
        stream.apply_account(epoch, a, 100, 1, Some(account(1)), Instant::now());
        stream.apply_account(epoch, closed, 100, 2, None, Instant::now());
        let rpc = RpcClient::streaming("http://unused.invalid".to_owned(), stream.clone())
            .unwrap()
            .with_recorder(Arc::new(replay::AccountRecorder::new(sequencer)));
        let keys = [a, closed, unknown];
        let first = rpc.get_multiple_accounts(&keys, None).await.unwrap();
        stream.apply_account(epoch, a, 101, 1, Some(account(2)), Instant::now());
        stream.apply_slot(epoch, 101, Instant::now());
        let second = rpc.get_multiple_accounts(&keys, None).await.unwrap();
        assert_eq!((first.slot, second.slot), (100, 101));

        // Rebuild the recorded responses exactly as `replay_atomic` does.
        let mut state = HashMap::new();
        let mut responses = Vec::new();
        for _ in 0..2 {
            let event = events
                .recv_timeout(Duration::from_secs(5))
                .expect("streamed batch recorded");
            let wal::EventBody::AccountBatch { keys, accounts } = event.body else {
                panic!("expected an account batch");
            };
            let restored = keys
                .iter()
                .zip(accounts)
                .map(|(key, record)| {
                    replay::restore_account(&mut state, key, record, event.global_seq)
                })
                .collect::<Result<Vec<_>>>()
                .unwrap();
            let keys = keys
                .iter()
                .map(|key| Pubkey::new_from_array(*key))
                .collect();
            responses.push((keys, event.source_seq, restored));
        }
        let replaying =
            RpcClient::replaying(Arc::new(replay::RecordedResponses::new(responses))).unwrap();
        for live in [first, second] {
            let replayed = replaying.get_multiple_accounts(&keys, None).await.unwrap();
            assert_eq!(replayed.slot, live.slot);
            assert_eq!(replayed.accounts, live.accounts);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_rewrite_is_not_published_as_a_change() {
        let (stream, epoch, _requests) = connected(FakeFetcher::new(0, 0), 1);
        let mut changes = stream.changes();
        let key = Pubkey::new_unique();
        assert!(stream.apply_account(epoch, key, 10, 1, Some(account(1)), Instant::now()));
        assert!(!stream.apply_account(epoch, key, 11, 2, Some(account(1)), Instant::now()));
        assert_eq!(changes.try_recv().unwrap().key, key);
        assert!(changes.try_recv().is_err());
    }

    #[test]
    fn messages_use_geyser_proto_field_tags() {
        // SubscribeRequest.ping = 9 (length-delimited), SubscribeRequestPing.id = 1.
        let ping = proto::SubscribeRequest {
            ping: Some(proto::SubscribeRequestPing { id: 7 }),
            ..Default::default()
        };
        assert_eq!(ping.encode_to_vec(), vec![0x4a, 0x02, 0x08, 0x07]);
        // SubscribeRequest.commitment = 6 (varint); CONFIRMED = 1.
        let commitment = proto::SubscribeRequest {
            commitment: Some(proto::CommitmentLevel::Confirmed as i32),
            ..Default::default()
        };
        assert_eq!(commitment.encode_to_vec(), vec![0x30, 0x01]);

        // SubscribeUpdate{ account(2): { account(1): {pubkey(1), lamports(2)=5,
        // owner(3), data(6)=[0xAB], write_version(7)=3 }, slot(2)=42 } }, plus an
        // unknown field 11 (created_at) that must be skipped.
        let key = [1_u8; 32];
        let owner = [2_u8; 32];
        let mut info = vec![0x0a, 32];
        info.extend(key);
        info.extend([0x10, 5, 0x1a, 32]);
        info.extend(owner);
        info.extend([0x32, 1, 0xab, 0x38, 3]);
        let mut account_update = vec![0x0a, info.len() as u8];
        account_update.extend(&info);
        account_update.extend([0x10, 42]);
        let mut update = vec![0x12, account_update.len() as u8];
        update.extend(&account_update);
        update.extend([0x5a, 0x02, 0x08, 0x01]);
        let decoded = proto::SubscribeUpdate::decode(update.as_slice()).unwrap();
        let Some(proto::subscribe_update::UpdateOneof::Account(account)) = decoded.update_oneof
        else {
            panic!("expected an account update, got {decoded:?}");
        };
        assert_eq!(account.slot, 42);
        let info = account.account.unwrap();
        assert_eq!(info.pubkey, key);
        assert_eq!(info.owner, owner);
        assert_eq!((info.lamports, info.write_version), (5, 3));
        assert_eq!(info.data, vec![0xab]);
    }
}
