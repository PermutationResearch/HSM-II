//! Builds fresh unsigned Solana transactions for a user's own wallet.
//!
//! This service only reads RPC state and returns a signable transaction. It
//! never receives a private key, signs, or submits a transaction.

use crate::{
    lst_carry::{LstCarryConfig, LstEntry, LstKind},
    lst_exec::{self, Direction},
    meteora::RpcClient,
    radar::Radar,
    sol_exec::{self, RouteEnvelope},
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use solana_sdk::pubkey::Pubkey;
use std::{str::FromStr, time::Duration};

const MAX_ROUTE_SOL_LAMPORTS: u64 = 10_000_000_000_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRequest {
    pub lst: String,
    pub direction: Direction,
    pub dex_pool: String,
    /// Exact SOL input in lamports.
    pub sol_in_lamports: u64,
    /// Required wSOL balance increase after any native SOL input is recovered.
    pub min_profit_lamports: u64,
    /// The user's Solana wallet. The matching key must sign the returned transaction.
    pub owner: String,
}

pub struct Builder {
    config: LstCarryConfig,
    rpc: RpcClient,
    http: reqwest::Client,
}

impl Builder {
    pub fn new(config: LstCarryConfig) -> Result<Self> {
        let rpc = RpcClient::new(config.rpc_url.clone())?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { config, rpc, http })
    }

    pub async fn build(&self, radar: &Radar, request: BuildRequest) -> Result<Value> {
        ensure!(!request.lst.trim().is_empty(), "lst is required");
        ensure!(!request.dex_pool.trim().is_empty(), "dex_pool is required");
        ensure!(
            request.sol_in_lamports > 0,
            "sol_in_lamports must be positive"
        );
        ensure!(
            request.sol_in_lamports <= MAX_ROUTE_SOL_LAMPORTS,
            "sol_in_lamports cannot exceed 10,000 SOL"
        );
        ensure!(
            request.min_profit_lamports > 0,
            "min_profit_lamports must be positive"
        );
        request
            .sol_in_lamports
            .checked_add(request.min_profit_lamports)
            .context("SOL input plus minimum profit overflows lamports")?;
        let owner =
            Pubkey::from_str(&request.owner).context("owner must be a Solana public key")?;
        let owner_text = owner.to_string();
        let mut config = self.config.clone();
        if !config
            .lsts
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case(&request.lst))
        {
            let profile = radar
                .datasets("lst_pool:")
                .into_iter()
                .find(|profile| {
                    profile["lst"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&request.lst))
                })
                .context("unknown LST; refresh Sanctum profiles first")?;
            config.lsts.push(LstEntry {
                name: profile["lst"]
                    .as_str()
                    .context("LST profile has no symbol")?
                    .to_owned(),
                mint: profile["mint"]
                    .as_str()
                    .context("LST profile has no mint")?
                    .to_owned(),
                stake_pool: profile["pool"]
                    .as_str()
                    .context("LST profile has no pool")?
                    .to_owned(),
                kind: LstKind::Spl,
            });
        }

        let candidate = lst_exec::candidate(
            &config,
            &self.rpc,
            &self.http,
            &request.lst,
            request.direction,
            &request.dex_pool,
            request.sol_in_lamports,
            request.min_profit_lamports,
            0,
            &owner_text,
        )
        .await?
        .context("the route no longer clears the requested minimum profit")?;
        let quote_account = candidate.trader.quote_account();
        let (pre_balance, missing_token_accounts) = self
            .token_account_state(&candidate.trader, &quote_account)
            .await?;
        let guard_minimum = pre_balance
            .checked_add(candidate.guard_extra)
            .and_then(|amount| amount.checked_add(candidate.min_profit))
            .context("profit guard threshold overflows token balance")?;
        let runtime = config.exec_dry_run.clone().unwrap_or_default();
        let envelope = RouteEnvelope {
            payer: owner,
            compute_unit_limit: runtime.compute_unit_limit,
            priority_micro_lamports: runtime.priority_micro_lamports,
            token_accounts: missing_token_accounts,
            // The wallet can choose its own sender. No tip is forced by this API.
            tip: None,
        };
        let instructions = sol_exec::compose(
            &envelope,
            candidate.legs.clone(),
            sol_exec::assert_token_amount_at_least(&quote_account, guard_minimum),
        );
        let (blockhash, last_valid_block_height, blockhash_slot) =
            sol_exec::latest_blockhash(&self.http, self.rpc.url()).await?;
        let transaction =
            sol_exec::compile(&owner, &instructions, &candidate.lookup_tables, blockhash)?;
        let transaction_base64 = sol_exec::to_base64(&transaction)?;
        let simulation =
            sol_exec::simulate(&self.http, self.rpc.url(), &transaction_base64).await?;
        ensure!(
            simulation.ok,
            "fresh route simulation failed: {}",
            simulation
                .error
                .as_ref()
                .map(Value::to_string)
                .unwrap_or_else(|| "unknown simulation error".to_owned())
        );

        Ok(json!({
            "status": "unsigned",
            "chain": "solana",
            "format": "solana_versioned_transaction_v0_base64",
            "transaction_base64": transaction_base64,
            "required_signers": [owner_text],
            "recent_blockhash": blockhash.to_string(),
            "last_valid_block_height": last_valid_block_height,
            "blockhash_context_slot": blockhash_slot,
            "route": {
                "lst": request.lst,
                "direction": request.direction,
                "dex_pool": request.dex_pool,
                "owner": owner_text,
                "sol_in_lamports": candidate.quote_in,
                "lst_amount_raw": candidate.base_amount,
                "expected_wsol_out_lamports": candidate.expected_quote_out,
                "min_profit_lamports": candidate.min_profit,
                "guard_extra_lamports": candidate.guard_extra,
                "preexisting_wsol_lamports": pre_balance,
                "quote_account": quote_account,
            },
            "simulation": simulation,
            "signed": false,
            "submitted": false,
            "note": "This is a fresh, unsigned transaction. The listed owner must sign it with their own Solana wallet and submit it before last_valid_block_height. The server never receives a private key, signs, or broadcasts. Wallet pays network fees and any required associated-account rent.",
        }))
    }

    async fn token_account_state(
        &self,
        trader: &sol_exec::Trader,
        quote_account: &Pubkey,
    ) -> Result<(u64, Vec<(Pubkey, Pubkey)>)> {
        let base_account = trader.base_account();
        let quote_address = *quote_account;
        let batch = self
            .rpc
            .get_multiple_accounts(&[base_account, quote_address], None)
            .await?;
        let sides = [(base_account, trader.base), (quote_address, trader.quote)];
        let mut quote_balance = 0;
        let mut missing = Vec::new();
        for ((address, side), account) in sides.iter().zip(batch.accounts) {
            let Some(account) = account else {
                missing.push((side.mint, side.program));
                continue;
            };
            ensure!(
                account.owner == side.program,
                "token associated account {address} is owned by an unexpected token program"
            );
            ensure!(
                account.data.len() >= 165,
                "token associated account {address} is truncated"
            );
            ensure!(
                account.data[..32] == side.mint.to_bytes(),
                "token associated account {address} has the wrong mint"
            );
            ensure!(
                account.data[32..64] == trader.owner.to_bytes(),
                "token associated account {address} has the wrong owner"
            );
            if address == quote_account {
                quote_balance = u64::from_le_bytes(account.data[64..72].try_into()?);
            }
        }
        Ok((quote_balance, missing))
    }
}
