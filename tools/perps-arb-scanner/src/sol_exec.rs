//! Solana execution core for atomic two-pool routes, in DRY-RUN mode.
//!
//! A route becomes one v0 transaction:
//! `[compute budget] [idempotent ATA creates] [swap on buy pool] [swap on sell pool]
//!  [profit assertion] [tip]`.
//! The assertion reverts the whole transaction unless the quote-token balance
//! grew by at least `min_profit`, so a stale or raced route costs nothing when
//! sent as a Jito bundle (a failing bundle never lands).
//!
//! Dry run means: build the exact transaction, simulate it against mainnet with
//! signature verification off (no key, no funds), and produce — but never send —
//! the Jito `sendBundle` and Helius Sender request bodies.

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use serde_json::{json, Value};
use solana_sdk::{
    compute_budget::ComputeBudgetInstruction,
    hash::Hash,
    instruction::{AccountMeta, Instruction},
    message::{v0, AddressLookupTableAccount, VersionedMessage},
    pubkey,
    pubkey::Pubkey,
    signature::Signature,
    transaction::VersionedTransaction,
};
use std::str::FromStr;

pub const SYSTEM_PROGRAM: Pubkey = pubkey!("11111111111111111111111111111111");
pub const TOKEN_PROGRAM: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const TOKEN_2022_PROGRAM: Pubkey = pubkey!("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
pub const ATA_PROGRAM: Pubkey = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub const LOOKUP_TABLE_PROGRAM: Pubkey = pubkey!("AddressLookupTab1e1111111111111111111111111");
pub const MEMO_PROGRAM: Pubkey = pubkey!("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
/// Lighthouse assertion program: MIT, OtterSec-audited (2024-05), no upgrade authority.
pub const LIGHTHOUSE_PROGRAM: Pubkey = pubkey!("L2TExMFKdjpN9kozasaurPirfHy9P8sbXoAN1qA3S95");

/// Jito block-engine tip accounts (`getTipAccounts`). Never put them in a lookup table.
pub const JITO_TIP_ACCOUNTS: [Pubkey; 8] = [
    pubkey!("96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5"),
    pubkey!("HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe"),
    pubkey!("Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY"),
    pubkey!("ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49"),
    pubkey!("DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh"),
    pubkey!("ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt"),
    pubkey!("DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL"),
    pubkey!("3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT"),
];
pub const JITO_MIN_TIP_LAMPORTS: u64 = 1_000;

/// Helius Sender tip accounts. Sender rejects a transaction without both a tip to
/// one of these and a `setComputeUnitPrice`.
pub const SENDER_TIP_ACCOUNTS: [Pubkey; 10] = [
    pubkey!("4ACfpUFoaSD9bfPdeu6DBt89gB6ENTeHBXCAi87NhDEE"),
    pubkey!("D2L6yPZ2FmmmTKPgzaMKdhu6EWZcTpLy1Vhx8uvZe7NZ"),
    pubkey!("9bnz4RShgq1hAnLnZbP8kbgBg1kEmcJBYQq3gQbmnSta"),
    pubkey!("5VY91ws6B2hMmBFRsXkoAAdsPHBJwRfBht4DXox3xkwn"),
    pubkey!("2nyhqdwKcJZR2vcqCyrYsaPVdAnFoJjiksCXJ7hfEYgD"),
    pubkey!("2q5pghRs6arqVjRvT5gfgWfWcHWmw1ZuCzphgd5KfWGJ"),
    pubkey!("wyvPkWjVZz1M8fHQnMMCDTQDbkManefNNhweYk5WkcF"),
    pubkey!("3KCKozbAaF75qEU33jtzozcJ29yJuaLJTy2jFdzUY8bT"),
    pubkey!("4vieeGHPYPG2MmyPRcYjdiDmmhN3ww7hsFNap8pVN3Ey"),
    pubkey!("4TQLFNWK8AovT1gFvda5jfw2oJeRMKEmw7aH6MGBJ3or"),
];
/// Helius Sender's default dual-route minimum. The 5,000-lamport minimum only
/// applies when a request explicitly opts into SWQoS-only routing; our payload
/// does not set that option, so economics and dry runs use the dual-route floor.
pub const SENDER_MIN_TIP_LAMPORTS: u64 = 1_000_000;

/// One side of the traded pair: its mint and the token program that owns the mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenSide {
    pub mint: Pubkey,
    pub program: Pubkey,
}

/// The wallet a route trades from; token accounts are its associated accounts.
#[derive(Debug, Clone, Copy)]
pub struct Trader {
    pub owner: Pubkey,
    pub base: TokenSide,
    pub quote: TokenSide,
}

impl Trader {
    pub fn base_account(&self) -> Pubkey {
        ata(&self.owner, &self.base.mint, &self.base.program)
    }
    pub fn quote_account(&self) -> Pubkey {
        ata(&self.owner, &self.quote.mint, &self.quote.program)
    }
    /// `(input side, input account, output side, output account)` for a direction.
    pub fn legs(&self, base_to_quote: bool) -> (TokenSide, Pubkey, TokenSide, Pubkey) {
        if base_to_quote {
            (
                self.base,
                self.base_account(),
                self.quote,
                self.quote_account(),
            )
        } else {
            (
                self.quote,
                self.quote_account(),
                self.base,
                self.base_account(),
            )
        }
    }
}

/// Lighthouse `AssertTokenAccount` (discriminator 9) with `Amount >= minimum`:
/// the transaction reverts unless `token_account` holds at least `minimum`.
pub fn assert_token_amount_at_least(token_account: &Pubkey, minimum: u64) -> Instruction {
    const ASSERT_TOKEN_ACCOUNT: u8 = 9;
    const LOG_SILENT: u8 = 0;
    const AMOUNT: u8 = 2;
    const GREATER_THAN_OR_EQUAL: u8 = 4;
    let mut data = vec![ASSERT_TOKEN_ACCOUNT, LOG_SILENT, AMOUNT];
    data.extend_from_slice(&minimum.to_le_bytes());
    data.push(GREATER_THAN_OR_EQUAL);
    Instruction {
        program_id: LIGHTHOUSE_PROGRAM,
        accounts: vec![AccountMeta::new_readonly(*token_account, false)],
        data,
    }
}

/// Associated token account of `owner` for `mint` under `token_program`.
pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[owner.as_ref(), token_program.as_ref(), mint.as_ref()],
        &ATA_PROGRAM,
    )
    .0
}

/// `CreateIdempotent` (instruction 1) of the associated token account program.
pub fn create_ata_idempotent(
    payer: &Pubkey,
    owner: &Pubkey,
    mint: &Pubkey,
    token_program: &Pubkey,
) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

pub fn compute_budget(unit_limit: u32, micro_lamports_per_unit: u64) -> [Instruction; 2] {
    [
        ComputeBudgetInstruction::set_compute_unit_limit(unit_limit),
        ComputeBudgetInstruction::set_compute_unit_price(micro_lamports_per_unit),
    ]
}

/// System program `Transfer` (instruction 2) of `lamports` to a tip account.
pub fn tip(payer: &Pubkey, tip_account: &Pubkey, lamports: u64) -> Instruction {
    let mut data = 2_u32.to_le_bytes().to_vec();
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*tip_account, false),
        ],
        data,
    }
}

/// Parses an address lookup table account: a 56-byte `LookupTableMeta`
/// (u32 tag, deactivation slot, last-extended slot and index, optional authority,
/// padding), then 32-byte addresses. Deactivated tables are refused.
pub fn parse_lookup_table(
    key: Pubkey,
    owner: &Pubkey,
    data: &[u8],
) -> Result<AddressLookupTableAccount> {
    const META: usize = 56;
    ensure!(
        *owner == LOOKUP_TABLE_PROGRAM,
        "{key} is not an address lookup table"
    );
    ensure!(
        data.len() >= META && (data.len() - META).is_multiple_of(32),
        "lookup table {key} has a malformed layout"
    );
    ensure!(
        data[..4] == 1_u32.to_le_bytes(),
        "lookup table {key} is not initialized"
    );
    let deactivation_slot = u64::from_le_bytes(data[4..12].try_into()?);
    ensure!(
        deactivation_slot == u64::MAX,
        "lookup table {key} is deactivated"
    );
    let addresses = data[META..]
        .chunks_exact(32)
        .map(|chunk| Pubkey::new_from_array(chunk.try_into().expect("32-byte chunk")))
        .collect();
    Ok(AddressLookupTableAccount { key, addresses })
}

/// Compiles an unsigned v0 transaction (default signatures). Accounts found in
/// `lookup_tables` are referenced by index. Simulation runs it with signature
/// verification off; a live send would sign it first.
pub fn compile(
    payer: &Pubkey,
    instructions: &[Instruction],
    lookup_tables: &[AddressLookupTableAccount],
    blockhash: Hash,
) -> Result<VersionedTransaction> {
    let message = v0::Message::try_compile(payer, instructions, lookup_tables, blockhash)
        .context("compiling v0 message")?;
    let signers = usize::from(message.header.num_required_signatures);
    ensure!(
        signers == 1,
        "route transaction must have exactly one signer, found {signers}"
    );
    Ok(VersionedTransaction {
        signatures: vec![Signature::default(); signers],
        message: VersionedMessage::V0(message),
    })
}

pub fn to_base64(transaction: &VersionedTransaction) -> Result<String> {
    let bytes = bincode::serialize(transaction).context("serializing transaction")?;
    // Solana packet limit: a larger transaction is rejected by every sender.
    ensure!(
        bytes.len() <= 1232,
        "transaction is {} bytes, over the 1232-byte packet limit",
        bytes.len()
    );
    Ok(STANDARD.encode(bytes))
}

/// Fetches the live blockhash and expiry metadata required for a wallet to sign
/// and submit a newly built transaction.
pub async fn latest_blockhash(http: &reqwest::Client, rpc_url: &str) -> Result<(Hash, u64, u64)> {
    let response: Value = http
        .post(rpc_url)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getLatestBlockhash",
            "params": [{"commitment": "confirmed"}],
        }))
        .send()
        .await
        .context("getLatestBlockhash request")?
        .error_for_status()
        .context("getLatestBlockhash returned an HTTP error")?
        .json()
        .await
        .context("getLatestBlockhash response")?;
    if let Some(error) = response.get("error") {
        bail!("getLatestBlockhash failed: {error}");
    }
    let result = &response["result"];
    let value = &result["value"];
    let hash = value["blockhash"]
        .as_str()
        .context("getLatestBlockhash omitted the blockhash")?;
    let height = value["lastValidBlockHeight"]
        .as_u64()
        .context("getLatestBlockhash omitted lastValidBlockHeight")?;
    let slot = result["context"]["slot"]
        .as_u64()
        .context("getLatestBlockhash omitted the context slot")?;
    Ok((
        Hash::from_str(hash).context("invalid recent blockhash")?,
        height,
        slot,
    ))
}

#[derive(Debug, Clone, Serialize)]
pub struct Simulation {
    pub ok: bool,
    pub error: Option<Value>,
    pub units_consumed: Option<u64>,
    pub logs: Vec<String>,
    pub slot: Option<u64>,
    /// Raw `innerInstructions` (jsonParsed where the RPC can parse them).
    #[serde(skip)]
    pub inner_instructions: Vec<Value>,
}

impl Simulation {
    /// Total SPL-token amount moved into `account` by `transfer`/`transferChecked`
    /// CPIs: what a swap actually paid out, independent of the prior balance.
    pub fn credited_to(&self, account: &Pubkey) -> u64 {
        let account = account.to_string();
        self.inner_instructions
            .iter()
            .filter_map(|group| group.get("instructions").and_then(Value::as_array))
            .flatten()
            .filter_map(|ix| ix.get("parsed"))
            .filter(|parsed| {
                matches!(
                    parsed["type"].as_str(),
                    Some("transfer" | "transferChecked")
                )
            })
            .filter(|parsed| parsed["info"]["destination"].as_str() == Some(account.as_str()))
            .filter_map(|parsed| {
                let info = &parsed["info"];
                info["amount"]
                    .as_str()
                    .or_else(|| info["tokenAmount"]["amount"].as_str())?
                    .parse::<u64>()
                    .ok()
            })
            .sum()
    }
}

/// `simulateTransaction` with `sigVerify: false` and a replaced blockhash: runs the
/// exact instructions against current state without any key or funds.
pub async fn simulate(
    http: &reqwest::Client,
    rpc_url: &str,
    transaction_b64: &str,
) -> Result<Simulation> {
    let response: Value = http
        .post(rpc_url)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "simulateTransaction",
            "params": [transaction_b64, {
                "encoding": "base64",
                "sigVerify": false,
                "replaceRecentBlockhash": true,
                "commitment": "processed",
                "innerInstructions": true,
            }],
        }))
        .send()
        .await
        .context("simulateTransaction request")?
        .json()
        .await
        .context("simulateTransaction response")?;
    if let Some(error) = response.get("error") {
        bail!("simulateTransaction failed: {error}");
    }
    let value = &response["result"]["value"];
    let error = value.get("err").filter(|err| !err.is_null()).cloned();
    Ok(Simulation {
        ok: error.is_none(),
        error,
        units_consumed: value.get("unitsConsumed").and_then(Value::as_u64),
        logs: value
            .get("logs")
            .and_then(Value::as_array)
            .map(|logs| {
                logs.iter()
                    .filter_map(|l| l.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        slot: response["result"]["context"]["slot"].as_u64(),
        inner_instructions: value
            .get("innerInstructions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    })
}

/// Request bodies a live sender would POST; the dry run records them instead.
#[derive(Debug, Clone, Serialize)]
pub struct DryRunPayloads {
    /// Jito block engine `sendBundle` (single-transaction bundle, base64).
    pub jito_send_bundle: Value,
    /// Helius Sender `sendTransaction` (skipPreflight, no retries: the tip pays for landing).
    pub sender_send_transaction: Value,
}

pub fn payloads(transaction_b64: &str) -> DryRunPayloads {
    DryRunPayloads {
        jito_send_bundle: json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "sendBundle",
            "params": [[transaction_b64], {"encoding": "base64"}],
        }),
        sender_send_transaction: json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "sendTransaction",
            "params": [transaction_b64, {"encoding": "base64", "skipPreflight": true, "maxRetries": 0}],
        }),
    }
}

/// Everything around the legs of one route transaction.
pub struct RouteEnvelope {
    pub payer: Pubkey,
    pub compute_unit_limit: u32,
    pub priority_micro_lamports: u64,
    /// `(mint, token program)` for each token account the legs touch.
    pub token_accounts: Vec<(Pubkey, Pubkey)>,
    /// `(tip account, lamports)`; `None` when the sender needs no tip.
    pub tip: Option<(Pubkey, u64)>,
}

/// Instruction order: budget, idempotent ATA creates, the legs, profit guard,
/// tip. The guard sits after every leg and before the tip, so a route that misses
/// its profit reverts before paying anyone.
pub fn compose(
    envelope: &RouteEnvelope,
    legs: impl IntoIterator<Item = Instruction>,
    guard: Instruction,
) -> Vec<Instruction> {
    let mut instructions = compute_budget(
        envelope.compute_unit_limit,
        envelope.priority_micro_lamports,
    )
    .to_vec();
    for (mint, token_program) in &envelope.token_accounts {
        instructions.push(create_ata_idempotent(
            &envelope.payer,
            &envelope.payer,
            mint,
            token_program,
        ));
    }
    instructions.extend(legs);
    instructions.push(guard);
    if let Some((account, lamports)) = envelope.tip {
        instructions.push(tip(&envelope.payer, &account, lamports));
    }
    instructions
}

/// One dry-run outcome, for the `exec_dry_runs` table.
#[derive(Debug, Clone, Serialize)]
pub struct ExecRecord {
    pub pair: String,
    pub route_key: String,
    pub buy_venue: String,
    pub sell_venue: String,
    pub quote_in: u64,
    pub base_amount: u64,
    /// Sell-leg output our quotes predicted, and what the simulation paid.
    pub expected_quote_out: u64,
    pub simulated_quote_out: u64,
    pub min_profit: u64,
    pub tip_lamports: u64,
    pub tx_bytes: usize,
    pub simulation: Simulation,
}

impl ExecRecord {
    pub fn questdb_line(&self, timestamp_ns: u64) -> Option<String> {
        use crate::questdb::Field;
        let int = |value: u64| Field::Int(i64::try_from(value).unwrap_or(i64::MAX));
        crate::questdb::line(
            "exec_dry_runs",
            &[
                ("pair", &self.pair),
                ("buy_venue", &self.buy_venue),
                ("sell_venue", &self.sell_venue),
                (
                    "outcome",
                    if self.simulation.ok { "ok" } else { "reverted" },
                ),
            ],
            &[
                ("route_key", Field::Str(self.route_key.clone())),
                ("quote_in", int(self.quote_in)),
                ("base_amount", int(self.base_amount)),
                ("expected_quote_out", int(self.expected_quote_out)),
                ("simulated_quote_out", int(self.simulated_quote_out)),
                ("min_profit", int(self.min_profit)),
                ("tip_lamports", int(self.tip_lamports)),
                ("tx_bytes", int(self.tx_bytes as u64)),
                (
                    "units_consumed",
                    int(self.simulation.units_consumed.unwrap_or(0)),
                ),
                ("slot", int(self.simulation.slot.unwrap_or(0))),
                (
                    "error",
                    Field::Str(
                        self.simulation
                            .error
                            .as_ref()
                            .map(Value::to_string)
                            .unwrap_or_default(),
                    ),
                ),
            ],
            timestamp_ns,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ata_matches_a_live_pump_pool_vault() {
        // Pump AMM pool 2cWGVhRA…keXk keeps its WSOL in the pool's associated token
        // account; the vault address was read from mainnet on 2026-09-30.
        let pool = pubkey!("2cWGVhRAo7SF6BtaNuivDSPCncGnEfLWwMPrKk5ikeXk");
        let wsol = pubkey!("So11111111111111111111111111111111111111112");
        let vault = pubkey!("9hLvK3ofCWRuXSurSUutvouddj7wnuPmfEvKFURsF2uu");
        assert_eq!(ata(&pool, &wsol, &TOKEN_PROGRAM), vault);
        assert_ne!(
            ata(&pool, &wsol, &TOKEN_2022_PROGRAM),
            vault,
            "token program is part of the seed"
        );
    }

    #[test]
    fn compiled_route_has_one_signer_and_fits_a_packet() {
        let payer = Pubkey::new_unique();
        let mint = Pubkey::new_unique();
        let mut instructions = compute_budget(400_000, 1_000).to_vec();
        instructions.push(create_ata_idempotent(&payer, &payer, &mint, &TOKEN_PROGRAM));
        instructions.push(tip(&payer, &Pubkey::new_unique(), 1_000));
        let transaction = compile(&payer, &instructions, &[], Hash::default()).unwrap();
        assert_eq!(transaction.signatures.len(), 1);
        let encoded = to_base64(&transaction).unwrap();
        let payload = payloads(&encoded);
        assert_eq!(payload.jito_send_bundle["params"][0][0], encoded);
        assert_eq!(
            payload.sender_send_transaction["params"][1]["skipPreflight"],
            true
        );
    }

    #[test]
    fn guard_runs_after_both_legs_and_before_the_tip() {
        let payer = Pubkey::new_unique();
        let tip_account = Pubkey::new_unique();
        let marker = |tag: u8| Instruction {
            program_id: Pubkey::new_unique(),
            accounts: vec![],
            data: vec![tag],
        };
        let envelope = RouteEnvelope {
            payer,
            compute_unit_limit: 300_000,
            priority_micro_lamports: 0,
            token_accounts: vec![(Pubkey::new_unique(), TOKEN_PROGRAM)],
            tip: Some((tip_account, 10_000)),
        };
        let instructions = compose(&envelope, [marker(1), marker(2)], marker(3));
        let tags: Vec<_> = instructions[3..6].iter().map(|ix| ix.data[0]).collect();
        assert_eq!(tags, [1, 2, 3], "legs then guard");
        assert_eq!(instructions.len(), 7, "budget x2, ATA, legs x2, guard, tip");
        assert!(
            instructions[6]
                .accounts
                .iter()
                .any(|meta| meta.pubkey == tip_account),
            "tip is last"
        );
    }

    #[test]
    fn tip_matches_the_system_transfer_encoding() {
        let (from, to) = (Pubkey::new_unique(), Pubkey::new_unique());
        #[allow(deprecated)]
        let reference = solana_sdk::system_instruction::transfer(&from, &to, 12_345);
        assert_eq!(tip(&from, &to, 12_345), reference);
    }

    #[test]
    fn lighthouse_assert_matches_the_program_layout() {
        let account = Pubkey::new_unique();
        let ix = assert_token_amount_at_least(&account, 0x0102_0304_0506_0708);
        assert_eq!(ix.data, [9, 0, 2, 8, 7, 6, 5, 4, 3, 2, 1, 4]);
        assert_eq!(ix.accounts, vec![AccountMeta::new_readonly(account, false)]);
    }

    #[test]
    fn credited_to_sums_parsed_transfers_into_one_account() {
        let target = Pubkey::new_unique();
        let other = Pubkey::new_unique().to_string();
        let simulation = Simulation {
            ok: true,
            error: None,
            units_consumed: None,
            logs: vec![],
            slot: None,
            inner_instructions: vec![json!({"index": 3, "instructions": [
                {"parsed": {"type": "transferChecked", "info": {"destination": target.to_string(), "tokenAmount": {"amount": "700"}}}},
                {"parsed": {"type": "transfer", "info": {"destination": other, "amount": "5"}}},
                {"parsed": {"type": "transfer", "info": {"destination": target.to_string(), "amount": "30"}}},
                {"programIdIndex": 9, "data": "opaque"},
            ]})],
        };
        assert_eq!(simulation.credited_to(&target), 730);
    }

    #[test]
    fn lookup_tables_parse_and_shrink_the_transaction() {
        let payer = Pubkey::new_unique();
        let pool_accounts: Vec<Pubkey> = (0..20).map(|_| Pubkey::new_unique()).collect();
        let swap = Instruction {
            program_id: Pubkey::new_unique(),
            accounts: pool_accounts
                .iter()
                .map(|key| AccountMeta::new(*key, false))
                .collect(),
            data: vec![0; 24],
        };
        let key = Pubkey::new_unique();
        let mut data = 1_u32.to_le_bytes().to_vec();
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        data.resize(56, 0);
        for address in &pool_accounts {
            data.extend_from_slice(address.as_ref());
        }
        let table = parse_lookup_table(key, &LOOKUP_TABLE_PROGRAM, &data).unwrap();
        assert_eq!(table.addresses, pool_accounts);
        let size = |tables: &[AddressLookupTableAccount]| {
            bincode::serialize(
                &compile(&payer, std::slice::from_ref(&swap), tables, Hash::default()).unwrap(),
            )
            .unwrap()
            .len()
        };
        let (plain, with_table) = (size(&[]), size(&[table]));
        // 20 keys leave the static list (20 × 32 bytes); the message gains the table
        // entry: its key (32), two index-list lengths (2) and 20 one-byte indexes.
        assert_eq!(
            plain - with_table,
            20 * 32 - (32 + 2 + 20),
            "{plain} -> {with_table}"
        );

        data[4..12].copy_from_slice(&7_u64.to_le_bytes());
        assert!(
            parse_lookup_table(key, &LOOKUP_TABLE_PROGRAM, &data).is_err(),
            "deactivated"
        );
        assert!(
            parse_lookup_table(key, &SYSTEM_PROGRAM, &data).is_err(),
            "wrong owner"
        );
    }

    #[test]
    fn oversized_transactions_are_refused() {
        let payer = Pubkey::new_unique();
        let big = Instruction {
            program_id: Pubkey::new_unique(),
            accounts: vec![],
            data: vec![0; 1300],
        };
        let transaction = compile(&payer, &[big], &[], Hash::default()).unwrap();
        assert!(to_base64(&transaction).is_err());
    }
}
