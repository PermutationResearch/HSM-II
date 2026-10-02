//! Dry-run executor for the Solana atomic lane.
//!
//! Every route the submit policy accepts arrives here with its two swap
//! instructions, built from the same snapshot that priced them. The executor adds
//! the Lighthouse profit guard and a tip, compiles the exact v0 transaction,
//! simulates it on mainnet as `simulate_as` (signature checks off, so no key is
//! involved), and records the outcome plus the Jito and Helius Sender request
//! bodies. Nothing is signed and nothing is sent.

use crate::{
    meteora::RpcClient,
    radar::Radar,
    sol_exec::{self, ExecRecord, RouteEnvelope, Trader},
    wal::{now_ns, EventBody, Sequencer},
};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::json;
use solana_sdk::{
    hash::Hash,
    instruction::Instruction,
    message::{AddressLookupTableAccount, VersionedMessage},
    pubkey::Pubkey,
};
use std::{str::FromStr, sync::Arc, time::Duration};
use tokio::sync::mpsc;

const HEALTH_KEY: &str = "exec dry-run";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ExecDryRunConfig {
    /// A funded wallet whose balances the simulation borrows. Only its public key
    /// is used; it never signs. It must hold each pair's quote token.
    pub simulate_as: String,
    pub compute_unit_limit: u32,
    pub priority_micro_lamports: u64,
    /// Simulations per minute; routes beyond the budget are dropped, not queued.
    pub max_per_minute: u32,
}

impl Default for ExecDryRunConfig {
    fn default() -> Self {
        Self {
            simulate_as: String::new(),
            // Measured on mainnet: one swap 35k–90k CU, ATA creates ~6k each,
            // the Lighthouse assertion ~700.
            compute_unit_limit: 300_000,
            priority_micro_lamports: 1_000,
            max_per_minute: 30,
        }
    }
}

/// Per-pair state the lane needs to hand routes to the executor.
#[derive(Debug, Clone)]
pub struct ExecHook {
    pub trader: Trader,
    pub lookup_tables: Arc<Vec<AddressLookupTableAccount>>,
    pub queue: mpsc::Sender<ExecCandidate>,
}

/// A policy-approved route, ready to be wrapped into a transaction.
#[derive(Debug, Clone)]
pub struct ExecCandidate {
    pub pair: String,
    pub route_key: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub trader: Trader,
    /// Buy (quote in, exact base out as minimum) then sell (that base in,
    /// `quote_in + min_profit` as minimum).
    pub legs: Vec<Instruction>,
    pub quote_in: u64,
    /// Quote the route spends from outside the quote token account (an LST
    /// premium route deposits native SOL), added to the guard threshold so the
    /// quote account must also recover it. Zero for swap-only routes.
    pub guard_extra: u64,
    pub base_amount: u64,
    pub expected_quote_out: u64,
    /// Quote units the quote account must gain (fee + tip in quote terms).
    pub min_profit: u64,
    pub tip_lamports: u64,
    pub observed_slot: u64,
    pub lookup_tables: Arc<Vec<AddressLookupTableAccount>>,
}

/// Starts the executor; the returned sender accepts candidates without blocking.
pub fn spawn(
    config: ExecDryRunConfig,
    rpc: RpcClient,
    radar: Arc<Radar>,
    sequencer: Option<Sequencer>,
    lines: Option<mpsc::Sender<String>>,
) -> mpsc::Sender<ExecCandidate> {
    let (sender, mut receiver) = mpsc::channel::<ExecCandidate>(8);
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("reqwest client with a timeout");
    tokio::spawn(async move {
        let spacing = Duration::from_millis(60_000 / u64::from(config.max_per_minute.max(1)));
        let mut pace = tokio::time::interval(spacing);
        pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut count: u64 = 0;
        radar.set_health(HEALTH_KEY, true, "waiting for a submit-worthy route");
        while let Some(candidate) = receiver.recv().await {
            pace.tick().await;
            count += 1;
            match dry_run(&config, &rpc, &http, &candidate, count).await {
                Ok((record, payloads)) => publish(
                    &radar,
                    sequencer.as_ref(),
                    lines.as_ref(),
                    &candidate,
                    count,
                    &record,
                    &payloads,
                ),
                Err(error) => radar.set_health(HEALTH_KEY, false, format!("#{count}: {error:#}")),
            }
        }
    });
    sender
}

/// Health line, QuestDB row and WAL observation for one finished dry run.
fn publish(
    radar: &Radar,
    sequencer: Option<&Sequencer>,
    lines: Option<&mpsc::Sender<String>>,
    candidate: &ExecCandidate,
    count: u64,
    record: &ExecRecord,
    payloads: &sol_exec::DryRunPayloads,
) {
    radar.record_dry_run("solana", json!(record));
    let outcome = if record.simulation.ok {
        "simulated ok"
    } else {
        "reverted"
    };
    radar.set_health(
        HEALTH_KEY,
        true,
        format!(
            "#{count} {}: {outcome} ({} bytes, {} CU)",
            candidate.route_key,
            record.tx_bytes,
            record.simulation.units_consumed.unwrap_or(0),
        ),
    );
    if let (Some(lines), Some(line)) = (lines, record.questdb_line(now_ns())) {
        let _ = lines.try_send(line);
    }
    if let Some(sequencer) = sequencer {
        sequencer.record(
            crate::solana_atomic::LANE,
            record.simulation.slot.unwrap_or(candidate.observed_slot),
            EventBody::Observation {
                kind: "exec_dry_run".to_owned(),
                json: json!({"record": record, "payloads": payloads}).to_string(),
            },
        );
    }
}

async fn dry_run(
    config: &ExecDryRunConfig,
    rpc: &RpcClient,
    http: &reqwest::Client,
    candidate: &ExecCandidate,
    count: u64,
) -> Result<(ExecRecord, sol_exec::DryRunPayloads)> {
    let trader = &candidate.trader;
    let quote_account = trader.quote_account();
    // Token accounts are created once, ahead of trading; creating them in the
    // route would not fit the packet limit.
    let accounts = rpc
        .get_multiple_accounts(&[quote_account, trader.base_account()], None)
        .await?;
    ensure!(
        accounts.accounts.iter().all(Option::is_some),
        "{} lacks a base or quote token account; create both once before trading",
        trader.owner
    );
    let pre_balance = u64::from_le_bytes(
        accounts.accounts[0]
            .as_ref()
            .and_then(|account| account.data.get(64..72))
            .context("token account layout")?
            .try_into()?,
    );
    let guard_minimum = pre_balance
        .checked_add(candidate.guard_extra)
        .and_then(|minimum| minimum.checked_add(candidate.min_profit))
        .context("guard threshold overflows")?;
    let build = |tip_account: Pubkey, tip_lamports: u64| -> Result<String> {
        let envelope = RouteEnvelope {
            payer: trader.owner,
            compute_unit_limit: config.compute_unit_limit,
            priority_micro_lamports: config.priority_micro_lamports,
            token_accounts: Vec::new(),
            tip: Some((tip_account, tip_lamports)),
        };
        let instructions = sol_exec::compose(
            &envelope,
            candidate.legs.clone(),
            sol_exec::assert_token_amount_at_least(&quote_account, guard_minimum),
        );
        let transaction = sol_exec::compile(
            &trader.owner,
            &instructions,
            &candidate.lookup_tables,
            Hash::default(),
        )?;
        // Jito ignores tips paid to an account loaded through a lookup table.
        let VersionedMessage::V0(message) = &transaction.message else {
            bail!("expected a v0 message");
        };
        ensure!(
            message.account_keys.contains(&tip_account),
            "tip account {tip_account} was resolved through a lookup table"
        );
        sol_exec::to_base64(&transaction)
    };
    // Rotate tip accounts so consecutive bundles do not contend for one write lock.
    let rotate = |accounts: &[Pubkey]| accounts[(count as usize) % accounts.len()];
    let jito_tip = candidate.tip_lamports.max(sol_exec::JITO_MIN_TIP_LAMPORTS);
    let jito = build(rotate(&sol_exec::JITO_TIP_ACCOUNTS), jito_tip)?;
    let sender = build(
        rotate(&sol_exec::SENDER_TIP_ACCOUNTS),
        candidate
            .tip_lamports
            .max(sol_exec::SENDER_MIN_TIP_LAMPORTS),
    )?;
    // The Jito and Sender variants differ only in the tip destination and amount.
    let simulation = sol_exec::simulate(http, rpc.url(), &jito).await?;
    let mut payloads = sol_exec::payloads(&jito);
    payloads.sender_send_transaction = sol_exec::payloads(&sender).sender_send_transaction;
    let tx_bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &jito)?.len();
    Ok((
        ExecRecord {
            pair: candidate.pair.clone(),
            route_key: candidate.route_key.clone(),
            buy_venue: candidate.buy_venue.clone(),
            sell_venue: candidate.sell_venue.clone(),
            quote_in: candidate.quote_in,
            base_amount: candidate.base_amount,
            expected_quote_out: candidate.expected_quote_out,
            simulated_quote_out: simulation.credited_to(&quote_account),
            min_profit: candidate.min_profit,
            tip_lamports: jito_tip,
            tx_bytes,
            simulation,
        },
        payloads,
    ))
}

/// Resolves the token programs of a pair's mints for `owner`'s associated accounts.
pub async fn trader(
    rpc: &RpcClient,
    owner: &str,
    base_mint: Pubkey,
    quote_mint: Pubkey,
) -> Result<Trader> {
    let owner = Pubkey::from_str(owner).context("exec_dry_run.simulate_as is not a public key")?;
    let mints = rpc
        .get_multiple_accounts(&[base_mint, quote_mint], None)
        .await?;
    let program = |index: usize| {
        mints.accounts[index]
            .as_ref()
            .map(|account| account.owner)
            .context("mint account not found")
    };
    Ok(Trader {
        owner,
        base: sol_exec::TokenSide {
            mint: base_mint,
            program: program(0)?,
        },
        quote: sol_exec::TokenSide {
            mint: quote_mint,
            program: program(1)?,
        },
    })
}

/// Public lookup tables that Jupiter's direct routes use on each of `venues`,
/// at the pair's smallest and largest size in both directions. For the dry run
/// only: live trading would use a table of our own.
#[allow(clippy::too_many_arguments)]
pub async fn lookup_tables(
    rpc: &RpcClient,
    http: &reqwest::Client,
    jupiter_url: &str,
    venues: &[crate::solana_venues::SolVenue],
    base_mint: Pubkey,
    quote_mint: Pubkey,
    quote_sizes: [u64; 2],
    user: &Pubkey,
) -> Result<Vec<AddressLookupTableAccount>> {
    let mut keys = Vec::new();
    for venue in venues {
        for amount in quote_sizes {
            // Failures only shrink the table set; the size check still applies.
            let found = crate::solana_venues::jupiter_lookup_tables(
                http,
                jupiter_url,
                *venue,
                &quote_mint,
                &base_mint,
                amount,
                user,
            )
            .await
            .unwrap_or_default();
            keys.extend(found);
        }
    }
    keys.sort_unstable();
    keys.dedup();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let accounts = rpc.get_multiple_accounts(&keys, None).await?;
    keys.iter()
        .zip(&accounts.accounts)
        .filter_map(|(key, account)| {
            let account = account.as_ref()?;
            sol_exec::parse_lookup_table(*key, &account.owner, &account.data).ok()
        })
        .map(Ok)
        .collect()
}
