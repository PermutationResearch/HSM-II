use anchor_lang::Discriminator;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use commons::dlmm::accounts::{BinArray, BinArrayBitmapExtension, LbPair};
use commons::{
    derive_bin_array_bitmap_extension, dlmm,
    extensions::LbPairExtension,
    get_bin_array_pubkeys_for_swap, pod_read_unaligned_skip_disc,
    quote::{quote_exact_in, quote_exact_out, SwapExactInQuote, SwapExactOutQuote},
};
use serde_json::{json, Value};
use solana_sdk::{
    account::Account,
    clock::Clock,
    pubkey::Pubkey,
    sysvar::{self, clock},
};
use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

#[derive(Clone)]
pub struct RpcClient {
    http: reqwest::Client,
    url: String,
    next_id: Arc<AtomicU64>,
    /// Live mode: every `getMultipleAccounts` response is also written to the WAL.
    recorder: Option<Arc<crate::replay::AccountRecorder>>,
    /// Replay mode: responses come from a recorded run instead of the network.
    replay: Option<Arc<crate::replay::RecordedResponses>>,
    /// Streaming mode: `getMultipleAccounts` is answered from a Yellowstone
    /// account cache (HTTP only for keys the stream has not confirmed).
    stream: Option<Arc<crate::yellowstone::AccountStream>>,
    /// Clones and clients pointed at the same URL share an HTTP request cadence.
    request_gate: RpcRequestGate,
    /// Every key requested through this handle (see `tracking_reads`).
    reads: Option<ReadSet>,
}

/// Keys read through a tracking `RpcClient`, in first-read order.
pub(crate) type ReadSet = Arc<Mutex<Vec<Pubkey>>>;

pub struct DlmmPoolState {
    pub pool_address: Pubkey,
    pub pair: LbPair,
    pub bitmap_extension: Option<BinArrayBitmapExtension>,
    pub bins: HashMap<Pubkey, BinArray>,
    pub clock: Clock,
    pub mint_x: Account,
    pub mint_y: Account,
    pub base_is_x: bool,
    pub rpc_slot: u64,
    pub observed_at: Instant,
}

#[derive(Debug, Clone, Copy)]
pub struct PoolQuote {
    /// Raw output for exact-input, or raw input (including pool fee) for exact-output.
    pub amount: u64,
    pub pool_fee_raw: u64,
    pub protocol_fee_raw: u64,
    pub fee_is_in_input_token: bool,
}

pub(crate) struct AccountBatch {
    pub slot: u64,
    pub accounts: Vec<Option<Account>>,
}

type RpcRequestGate = Arc<tokio::sync::Mutex<Option<Instant>>>;

fn shared_request_gate(url: &str) -> RpcRequestGate {
    static GATES: std::sync::OnceLock<Mutex<HashMap<String, RpcRequestGate>>> =
        std::sync::OnceLock::new();
    let mut gates = GATES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(
        gates
            .entry(url.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))),
    )
}

const HTTP_RPC_MIN_SPACING: std::time::Duration = std::time::Duration::from_millis(150);

impl RpcClient {
    pub fn new(url: String) -> Result<Self> {
        let request_gate = shared_request_gate(&url);
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()?,
            url,
            next_id: Arc::new(AtomicU64::new(1)),
            recorder: None,
            replay: None,
            stream: None,
            request_gate,
            reads: None,
        })
    }

    /// A client whose account reads come from `stream`. `url` is still used for
    /// pool discovery (`getProgramAccounts`).
    pub(crate) fn streaming(
        url: String,
        stream: Arc<crate::yellowstone::AccountStream>,
    ) -> Result<Self> {
        let mut client = Self::new(url)?;
        client.stream = Some(stream);
        Ok(client)
    }

    /// JSON-RPC endpoint (also used for `simulateTransaction`).
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    /// True when reads are served from a Yellowstone account stream.
    pub(crate) fn is_streaming(&self) -> bool {
        self.stream.is_some()
    }

    /// A clone of this client that also records every key it reads.
    pub(crate) fn tracking_reads(&self) -> (Self, ReadSet) {
        let reads = ReadSet::default();
        let mut client = self.clone();
        client.reads = Some(reads.clone());
        (client, reads)
    }

    async fn wait_for_http_slot(&self) {
        let mut previous = self.request_gate.lock().await;
        if let Some(last) = *previous {
            tokio::time::sleep_until((last + HTTP_RPC_MIN_SPACING).into()).await;
        }
        *previous = Some(Instant::now());
    }

    pub fn with_recorder(mut self, recorder: Arc<crate::replay::AccountRecorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// A client that answers `getMultipleAccounts` from recorded responses only.
    pub fn replaying(responses: Arc<crate::replay::RecordedResponses>) -> Result<Self> {
        let mut client = Self::new("replay://".to_owned())?;
        client.replay = Some(responses);
        Ok(client)
    }

    /// Discover DLMM LB pairs for exactly one mint pair from the on-chain program.
    /// The SDK account is `repr(C)`/bytemuck serialized, so offsets come from the
    /// pinned `LbPair` type instead of duplicated magic numbers.
    pub async fn discover_dlmm_pools(
        &self,
        base_mint_address: &str,
        quote_mint_address: &str,
    ) -> Result<Vec<String>> {
        let base = Pubkey::from_str(base_mint_address).context("invalid base mint")?;
        let quote = Pubkey::from_str(quote_mint_address).context("invalid quote mint")?;
        ensure!(base != quote, "base mint and quote mint must differ");

        let token_x_offset = 8 + std::mem::offset_of!(LbPair, token_x_mint);
        let token_y_offset = 8 + std::mem::offset_of!(LbPair, token_y_mint);
        let orientations = [
            (token_x_offset, base, token_y_offset, quote),
            (token_x_offset, quote, token_y_offset, base),
        ];
        let mut pool_vaults = HashMap::<String, (Pubkey, Pubkey)>::new();

        for (x_offset, x_mint, y_offset, y_mint) in orientations {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let response: Value = self
                .http
                .post(&self.url)
                .json(&json!({
                    "jsonrpc":"2.0",
                    "id":id,
                    "method":"getProgramAccounts",
                    "params":[dlmm::ID.to_string(), {
                        "encoding":"base64",
                        "commitment":"confirmed",
                        "filters":[
                            {"memcmp":{"offset":x_offset,"bytes":x_mint.to_string()}},
                            {"memcmp":{"offset":y_offset,"bytes":y_mint.to_string()}}
                        ]
                    }]
                }))
                .send()
                .await
                .context("sending Solana DLMM pool-discovery request")?
                .error_for_status()
                .context("Solana RPC returned an HTTP error during pool discovery")?
                .json()
                .await
                .context("decoding Solana DLMM pool-discovery response")?;

            if let Some(error) = response.get("error") {
                bail!("Solana RPC getProgramAccounts failed: {error}");
            }
            let accounts = response
                .pointer("/result/value")
                .or_else(|| response.get("result"))
                .and_then(Value::as_array)
                .context("Solana RPC pool-discovery response has no account list")?;

            for entry in accounts {
                let address = entry
                    .get("pubkey")
                    .and_then(Value::as_str)
                    .context("discovered Solana account has no public key")?;
                let account_value = entry
                    .get("account")
                    .context("discovered Solana account has no account data")?;
                let account = decode_account(account_value)?
                    .context("discovered DLMM account is unexpectedly null")?;
                if account.owner != dlmm::ID {
                    continue;
                }
                if account.data.get(..LbPair::DISCRIMINATOR.len()) != Some(LbPair::DISCRIMINATOR)
                    || account.data.len() < 8 + std::mem::size_of::<LbPair>()
                {
                    continue;
                }
                let pair: LbPair = pod_read_unaligned_skip_disc(&account.data)
                    .context("decoding discovered Meteora LB pair")?;
                if (pair.token_x_mint == base && pair.token_y_mint == quote)
                    || (pair.token_x_mint == quote && pair.token_y_mint == base)
                {
                    // Disabled pairs cannot produce an executable swap quote.
                    if pair.status == 0 {
                        pool_vaults.insert(address.to_owned(), (pair.reserve_x, pair.reserve_y));
                    }
                }
            }
        }

        let mut vault_keys = HashSet::new();
        for (reserve_x, reserve_y) in pool_vaults.values() {
            vault_keys.insert(*reserve_x);
            vault_keys.insert(*reserve_y);
        }
        let vault_keys: Vec<_> = vault_keys.into_iter().collect();
        let mut vault_amounts = HashMap::<Pubkey, u64>::new();
        for chunk in vault_keys.chunks(100) {
            let batch = self
                .get_multiple_accounts(chunk, None)
                .await
                .context("reading DLMM token-vault balances during pool discovery")?;
            for (key, account) in chunk.iter().zip(batch.accounts) {
                if let Some(account) = account {
                    if let Some(amount) = token_account_amount(&account) {
                        vault_amounts.insert(*key, amount);
                    }
                }
            }
        }

        // Vault-balance product ranks pools by available two-sided reserve depth
        // for the same token pair. Keep all results ordered so the caller can cap
        // the scan set for rate-limited public RPCs.
        let mut pools: Vec<(u128, String)> = pool_vaults
            .into_iter()
            .filter_map(|(address, (reserve_x, reserve_y))| {
                let x_amount = *vault_amounts.get(&reserve_x)?;
                let y_amount = *vault_amounts.get(&reserve_y)?;
                let score = u128::from(x_amount) * u128::from(y_amount);
                (score > 0).then_some((score, address))
            })
            .collect();
        pools.sort_by(|(score_a, address_a), (score_b, address_b)| {
            score_b.cmp(score_a).then_with(|| address_a.cmp(address_b))
        });
        Ok(pools.into_iter().map(|(_, address)| address).collect())
    }

    pub(crate) async fn get_multiple_accounts(
        &self,
        keys: &[Pubkey],
        min_context_slot: Option<u64>,
    ) -> Result<AccountBatch> {
        ensure!(
            !keys.is_empty(),
            "getMultipleAccounts needs at least one key"
        );
        ensure!(
            keys.len() <= 100,
            "getMultipleAccounts request exceeds the 100-account RPC limit"
        );
        if let Some(reads) = &self.reads {
            let mut reads = reads
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for key in keys {
                if !reads.contains(key) {
                    reads.push(*key);
                }
            }
        }
        if let Some(replay) = &self.replay {
            let (slot, accounts) = replay.take(keys)?;
            return Ok(AccountBatch { slot, accounts });
        }
        if let Some(stream) = &self.stream {
            let batch = stream.snapshot(keys, min_context_slot).await?;
            // Recorded exactly like an HTTP response, so WAL replay is unchanged.
            if let Some(recorder) = &self.recorder {
                recorder.record(batch.slot, keys, &batch.accounts);
            }
            return Ok(batch);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut options = json!({"encoding":"base64", "commitment":"processed"});
        if let Some(slot) = min_context_slot {
            options["minContextSlot"] = json!(slot);
        }
        let key_strings: Vec<String> = keys.iter().map(ToString::to_string).collect();
        let body = json!({
            "jsonrpc":"2.0",
            "id":id,
            "method":"getMultipleAccounts",
            "params":[key_strings, options]
        });
        // Public endpoints answer bursts with 429; back off briefly instead of
        // failing the whole pool refresh. Other HTTP errors fail immediately.
        let mut backoff = std::time::Duration::from_millis(250);
        let mut attempt = 0;
        let http_response = loop {
            self.wait_for_http_slot().await;
            let response = self
                .http
                .post(&self.url)
                .json(&body)
                .send()
                .await
                .context("sending Solana getMultipleAccounts request")?;
            if response.status().as_u16() != 429 || attempt == 5 {
                break response;
            }
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map(std::time::Duration::from_secs);
            attempt += 1;
            tokio::time::sleep(
                retry_after
                    .unwrap_or(backoff)
                    .min(std::time::Duration::from_secs(30)),
            )
            .await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(4));
        };
        let response: Value = http_response
            .error_for_status()
            .context("Solana RPC returned an HTTP error")?
            .json()
            .await
            .context("decoding Solana RPC response")?;
        if let Some(error) = response.get("error") {
            bail!("Solana RPC getMultipleAccounts failed: {error}");
        }
        let result = response
            .get("result")
            .context("Solana RPC response has no result")?;
        let slot = result
            .pointer("/context/slot")
            .and_then(Value::as_u64)
            .context("Solana RPC response has no context slot")?;
        let values = result
            .get("value")
            .and_then(Value::as_array)
            .context("Solana RPC response has no account values")?;
        ensure!(
            values.len() == keys.len(),
            "Solana RPC returned a different number of accounts than requested"
        );
        let accounts = values
            .iter()
            .map(decode_account)
            .collect::<Result<Vec<_>>>()?;
        if let Some(recorder) = &self.recorder {
            recorder.record(slot, keys, &accounts);
        }
        Ok(AccountBatch { slot, accounts })
    }

    pub async fn load_dlmm_pool(
        &self,
        pool_address: &str,
        base_mint_address: &str,
        quote_mint_address: &str,
        base_decimals: u8,
        quote_decimals: u8,
        bin_arrays_per_direction: u8,
    ) -> Result<DlmmPoolState> {
        let pool_address =
            Pubkey::from_str(pool_address).context("invalid Meteora pool address")?;
        let base_mint =
            Pubkey::from_str(base_mint_address).context("invalid configured base mint")?;
        let quote_mint =
            Pubkey::from_str(quote_mint_address).context("invalid configured quote mint")?;
        let (bitmap_key, _) = derive_bin_array_bitmap_extension(pool_address);

        let discovery = self
            .get_multiple_accounts(&[pool_address, bitmap_key], None)
            .await?;
        let discovered_pair_account = required_account(&discovery.accounts, 0, "LB pair")?;
        verify_owner(discovered_pair_account, dlmm::ID, "LB pair")?;
        let discovered_pair: LbPair = pod_read_unaligned_skip_disc(&discovered_pair_account.data)
            .context("decoding Meteora LB pair")?;
        let discovered_bitmap = match discovery.accounts.get(1).and_then(Option::as_ref) {
            Some(account) => {
                verify_owner(account, dlmm::ID, "bin-array bitmap extension")?;
                Some(
                    pod_read_unaligned_skip_disc::<BinArrayBitmapExtension>(&account.data)
                        .context("decoding Meteora bitmap extension")?,
                )
            }
            None => None,
        };
        verify_pair_mints(&discovered_pair, base_mint, quote_mint)?;

        let x_mint = discovered_pair.token_x_mint;
        let y_mint = discovered_pair.token_y_mint;
        let mut bin_keys = needed_bin_keys(
            pool_address,
            &discovered_pair,
            discovered_bitmap.as_ref(),
            bin_arrays_per_direction,
        )?;
        ensure!(
            !bin_keys.is_empty(),
            "Meteora pool {} has no initialized bin arrays",
            pool_address
        );

        for attempt in 0..3 {
            let mut keys = vec![pool_address, bitmap_key, clock::ID, x_mint, y_mint];
            keys.extend(bin_keys.iter().copied());
            let batch = self
                // The RPC server may serve a lagging load-balanced replica on
                // the next request. All quote inputs are fetched together here,
                // so this batch is coherent without requiring it to reach the
                // slot returned by the discovery request. The active-bin check
                // below retries if the pair moved into bins not in this batch.
                .get_multiple_accounts(&keys, None)
                .await?;
            let pair_account = required_account(&batch.accounts, 0, "LB pair")?;
            verify_owner(pair_account, dlmm::ID, "LB pair")?;
            let pair: LbPair = pod_read_unaligned_skip_disc(&pair_account.data)
                .context("decoding Meteora LB pair")?;
            verify_pair_mints(&pair, base_mint, quote_mint)?;
            let bitmap = match batch.accounts.get(1).and_then(Option::as_ref) {
                Some(account) => {
                    verify_owner(account, dlmm::ID, "bin-array bitmap extension")?;
                    Some(
                        pod_read_unaligned_skip_disc::<BinArrayBitmapExtension>(&account.data)
                            .context("decoding Meteora bitmap extension")?,
                    )
                }
                None => None,
            };

            let current_keys = needed_bin_keys(
                pool_address,
                &pair,
                bitmap.as_ref(),
                bin_arrays_per_direction,
            )?;
            let mut expanded = false;
            for key in current_keys {
                if !bin_keys.contains(&key) {
                    bin_keys.push(key);
                    expanded = true;
                }
            }
            if expanded {
                ensure!(
                    attempt < 2,
                    "Meteora active bins moved repeatedly while loading pool state"
                );
                continue;
            }

            let clock_account = required_account(&batch.accounts, 2, "Clock sysvar")?;
            verify_owner(clock_account, sysvar::ID, "Clock sysvar")?;
            let clock_state: Clock = bincode::deserialize(&clock_account.data)
                .context("decoding Solana Clock sysvar")?;
            let mint_x = required_account(&batch.accounts, 3, "token X mint")?.clone();
            let mint_y = required_account(&batch.accounts, 4, "token Y mint")?.clone();
            let token_programs = pair
                .get_token_programs()
                .context("reading Meteora token programs")?;
            ensure!(
                mint_x.owner == token_programs[0],
                "token X mint is owned by an unexpected token program"
            );
            ensure!(
                mint_y.owner == token_programs[1],
                "token Y mint is owned by an unexpected token program"
            );
            let (actual_base_decimals, actual_quote_decimals) = if pair.token_x_mint == base_mint {
                (mint_decimals(&mint_x)?, mint_decimals(&mint_y)?)
            } else {
                (mint_decimals(&mint_y)?, mint_decimals(&mint_x)?)
            };
            ensure!(
                actual_base_decimals == base_decimals,
                "configured base decimals ({base_decimals}) do not match mint ({actual_base_decimals})"
            );
            ensure!(
                actual_quote_decimals == quote_decimals,
                "configured quote decimals ({quote_decimals}) do not match mint ({actual_quote_decimals})"
            );

            let mut bins = HashMap::with_capacity(bin_keys.len());
            for (offset, key) in bin_keys.iter().enumerate() {
                let account = required_account(&batch.accounts, offset + 5, "Meteora bin array")?;
                verify_owner(account, dlmm::ID, "Meteora bin array")?;
                let bin_array: BinArray = pod_read_unaligned_skip_disc(&account.data)
                    .with_context(|| format!("decoding Meteora bin array {key}"))?;
                bins.insert(*key, bin_array);
            }

            return Ok(DlmmPoolState {
                pool_address,
                pair,
                bitmap_extension: bitmap,
                bins,
                clock: clock_state,
                mint_x,
                mint_y,
                base_is_x: pair.token_x_mint == base_mint,
                rpc_slot: batch.slot,
                observed_at: Instant::now(),
            });
        }
        bail!("could not obtain a coherent Meteora pool snapshot")
    }
}

impl DlmmPoolState {
    pub fn quote_base_to_quote(&self, amount_base_raw: u64) -> Result<PoolQuote> {
        let swap_for_y = self.base_is_x;
        let quote: SwapExactInQuote = quote_exact_in(
            self.pool_address,
            &self.pair,
            amount_base_raw,
            swap_for_y,
            self.bins.clone(),
            self.bitmap_extension.as_ref(),
            &self.clock,
            &self.mint_x,
            &self.mint_y,
        )
        .context("Meteora exact-input quote failed")?;
        Ok(PoolQuote {
            amount: quote.amount_out,
            pool_fee_raw: quote.fee,
            protocol_fee_raw: quote.protocol_fee,
            fee_is_in_input_token: self.pair.fee_on_input(swap_for_y),
        })
    }

    pub fn quote_quote_to_base(&self, amount_base_out_raw: u64) -> Result<PoolQuote> {
        let swap_for_y = !self.base_is_x;
        let quote: SwapExactOutQuote = quote_exact_out(
            self.pool_address,
            &self.pair,
            amount_base_out_raw,
            swap_for_y,
            self.bins.clone(),
            self.bitmap_extension.as_ref(),
            &self.clock,
            &self.mint_x,
            &self.mint_y,
        )
        .context("Meteora exact-output quote failed")?;
        Ok(PoolQuote {
            // `amount_in` already includes the pool fee; `fee` is a reporting field.
            amount: quote.amount_in,
            pool_fee_raw: quote.fee,
            protocol_fee_raw: quote.protocol_fee,
            fee_is_in_input_token: self.pair.fee_on_input(swap_for_y),
        })
    }
}

impl DlmmPoolState {
    /// Exact-input quote → base (the scanner's other quote→base path is exact-output).
    pub fn quote_quote_in_to_base(&self, amount_quote_raw: u64) -> Result<PoolQuote> {
        let swap_for_y = !self.base_is_x;
        let quote: SwapExactInQuote = quote_exact_in(
            self.pool_address,
            &self.pair,
            amount_quote_raw,
            swap_for_y,
            self.bins.clone(),
            self.bitmap_extension.as_ref(),
            &self.clock,
            &self.mint_x,
            &self.mint_y,
        )
        .context("Meteora exact-input quote failed")?;
        Ok(PoolQuote {
            amount: quote.amount_out,
            pool_fee_raw: quote.fee,
            protocol_fee_raw: quote.protocol_fee,
            fee_is_in_input_token: self.pair.fee_on_input(swap_for_y),
        })
    }
}

impl crate::atomic::PoolQuoter for DlmmPoolState {
    fn venue(&self) -> &'static str {
        "meteora_dlmm"
    }

    fn pool_address(&self) -> String {
        self.pool_address.to_string()
    }

    fn quote_exact_in(&self, base_to_quote: bool, amount_in: u64) -> Option<u64> {
        let quote = if base_to_quote {
            self.quote_base_to_quote(amount_in)
        } else {
            self.quote_quote_in_to_base(amount_in)
        };
        quote.ok().map(|quote| quote.amount)
    }

    fn observed_slot(&self) -> u64 {
        self.rpc_slot
    }

    fn swap_instruction(
        &self,
        trader: &crate::sol_exec::Trader,
        base_to_quote: bool,
        amount_in: u64,
        min_out: u64,
    ) -> Result<solana_sdk::instruction::Instruction> {
        use anchor_lang::{InstructionData, ToAccountMetas};
        use solana_sdk::instruction::{AccountMeta, Instruction};
        // Token-2022 extensions may add transfer-hook accounts ahead of the bin
        // arrays; those pools are refused rather than sent an incomplete account list.
        let token_2022 = Pubkey::from_str(crate::raydium_cpmm::TOKEN_2022_PROGRAM)?;
        ensure!(
            [&self.mint_x, &self.mint_y]
                .iter()
                .all(|mint| !(mint.owner == token_2022 && mint.data.len() > 82)),
            "DLMM pool {} has a Token-2022 mint with extensions",
            self.pool_address
        );
        let swap_for_y = base_to_quote == self.base_is_x;
        let (_, user_in, _, user_out) = trader.legs(base_to_quote);
        let [program_x, program_y] = self
            .pair
            .get_token_programs()
            .context("reading Meteora token programs")?;
        let (bitmap_key, _) = derive_bin_array_bitmap_extension(self.pool_address);
        let mut accounts = dlmm::client::accounts::Swap2 {
            lb_pair: self.pool_address,
            // `None` optional accounts are encoded as the program id.
            bin_array_bitmap_extension: Some(if self.bitmap_extension.is_some() {
                bitmap_key
            } else {
                dlmm::ID
            }),
            reserve_x: self.pair.reserve_x,
            reserve_y: self.pair.reserve_y,
            user_token_in: user_in,
            user_token_out: user_out,
            token_x_mint: self.pair.token_x_mint,
            token_y_mint: self.pair.token_y_mint,
            oracle: self.pair.oracle,
            host_fee_in: Some(dlmm::ID),
            user: trader.owner,
            token_x_program: program_x,
            token_y_program: program_y,
            memo_program: crate::sol_exec::MEMO_PROGRAM,
            event_authority: commons::derive_event_authority_pda().0,
            program: dlmm::ID,
        }
        .to_account_metas(None);
        accounts.extend(
            self.bin_arrays_for_swap(swap_for_y, amount_in)?
                .into_iter()
                .map(|key| AccountMeta::new(key, false)),
        );
        Ok(Instruction {
            program_id: dlmm::ID,
            accounts,
            data: dlmm::client::args::Swap2 {
                amount_in,
                min_amount_out: min_out,
                remaining_accounts_info: dlmm::types::RemainingAccountsInfo { slices: vec![] },
            }
            .data(),
        })
    }
}

impl DlmmPoolState {
    /// Bin arrays an exact-input swap crosses, in traversal order: the shortest
    /// prefix of the loaded arrays that fills it, plus one spare for price drift.
    fn bin_arrays_for_swap(&self, swap_for_y: bool, amount_in: u64) -> Result<Vec<Pubkey>> {
        let walk: Vec<Pubkey> = get_bin_array_pubkeys_for_swap(
            self.pool_address,
            &self.pair,
            self.bitmap_extension.as_ref(),
            swap_for_y,
            u8::try_from(self.bins.len()).unwrap_or(u8::MAX),
        )
        .context("discovering Meteora bin arrays")?
        .into_iter()
        .filter(|key| self.bins.contains_key(key))
        .collect();
        let mut last_error = None;
        for used in 1..=walk.len() {
            let bins = walk[..used]
                .iter()
                .map(|key| (*key, self.bins[key]))
                .collect();
            match quote_exact_in(
                self.pool_address,
                &self.pair,
                amount_in,
                swap_for_y,
                bins,
                self.bitmap_extension.as_ref(),
                &self.clock,
                &self.mint_x,
                &self.mint_y,
            ) {
                Ok(_) => return Ok(walk[..(used + 1).min(walk.len())].to_vec()),
                Err(error) => last_error = Some(error),
            }
        }
        match last_error {
            Some(error) => {
                Err(error.context("DLMM swap does not fill within the loaded bin arrays"))
            }
            None => bail!("DLMM pool {} has no loaded bin arrays", self.pool_address),
        }
    }
}

fn needed_bin_keys(
    pool: Pubkey,
    pair: &LbPair,
    bitmap: Option<&BinArrayBitmapExtension>,
    count: u8,
) -> Result<Vec<Pubkey>> {
    let mut keys = HashSet::new();
    for swap_for_y in [true, false] {
        let direction_keys = get_bin_array_pubkeys_for_swap(pool, pair, bitmap, swap_for_y, count)
            .context("discovering Meteora bin arrays")?;
        keys.extend(direction_keys);
    }
    let mut keys: Vec<_> = keys.into_iter().collect();
    keys.sort_unstable();
    Ok(keys)
}

fn verify_pair_mints(pair: &LbPair, base: Pubkey, quote: Pubkey) -> Result<()> {
    ensure!(
        (pair.token_x_mint == base && pair.token_y_mint == quote)
            || (pair.token_x_mint == quote && pair.token_y_mint == base),
        "configured mints do not match the allowlisted Meteora pool"
    );
    Ok(())
}

fn required_account<'a>(
    accounts: &'a [Option<Account>],
    index: usize,
    name: &str,
) -> Result<&'a Account> {
    accounts
        .get(index)
        .and_then(Option::as_ref)
        .with_context(|| format!("Solana RPC did not return {name}"))
}

fn verify_owner(account: &Account, expected: Pubkey, name: &str) -> Result<()> {
    ensure!(
        account.owner == expected,
        "{name} has unexpected program owner {}",
        account.owner
    );
    Ok(())
}

fn mint_decimals(account: &Account) -> Result<u8> {
    account
        .data
        .get(44)
        .copied()
        .context("token mint account is too short to contain decimals")
}

fn token_account_amount(account: &Account) -> Option<u64> {
    let bytes: [u8; 8] = account.data.get(64..72)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn decode_account(value: &Value) -> Result<Option<Account>> {
    if value.is_null() {
        return Ok(None);
    }
    let encoded = value
        .get("data")
        .and_then(Value::as_array)
        .and_then(|array| array.first())
        .and_then(Value::as_str)
        .context("Solana account data is missing base64 bytes")?;
    let data = STANDARD
        .decode(encoded)
        .context("base64 decoding Solana account")?;
    let owner = value
        .get("owner")
        .and_then(Value::as_str)
        .context("Solana account owner is missing")?;
    Ok(Some(Account {
        lamports: value
            .get("lamports")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        data,
        owner: Pubkey::from_str(owner).context("decoding Solana account owner")?,
        executable: value
            .get("executable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        rent_epoch: value
            .get("rentEpoch")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
    }))
}
