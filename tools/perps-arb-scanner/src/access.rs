//! Stake-for-access: a wallet signs a challenge, the server reads the wallet's
//! active stake in `AccessStaking` (contracts/src/AccessStaking.sol), and issues
//! an API key whose scopes and rate limit come from the highest tier that stake
//! meets.
//!
//! The tier is not fixed at issue time. Every request re-checks the wallet's
//! stake through a cache of `recheck_secs`, so a wallet that unstakes (which the
//! contract makes immediate) loses or narrows its access within that window.
//! One key per wallet: issuing a new key revokes the previous one.
//!
//! The server never signs anything or holds a key; it only verifies a personal
//! signature (EIP-191) and reads `stakeOf` with `eth_call`.

use crate::{api::Scope, evm::EvmRpc};
use alloy_primitives::{Address, Signature, U256};
use alloy_sol_types::{sol, SolCall};
use anyhow::{ensure, Context, Result};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    future::Future,
    path::PathBuf,
    pin::Pin,
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

sol! {
    function stakeOf(address account) external view returns (uint256);
    function approve(address spender, uint256 amount) external returns (bool);
    function notifyRevenue(uint256 amount) external;
}

/// The approval and `notifyRevenue` transactions for a revenue payment, as JSON
/// for a multisig. Nothing is signed or sent.
pub fn revenue_calldata(
    staking: &str,
    revenue_token: &str,
    amount: &str,
    decimals: u32,
) -> Result<String> {
    let staking = Address::from_str(staking).context("--staking")?;
    let token = Address::from_str(revenue_token).context("--revenue-token")?;
    let raw = raw_amount(amount, decimals)?;
    ensure!(raw > U256::ZERO, "amount must be positive");
    let hex_of = |data: Vec<u8>| format!("0x{}", hex::encode(data));
    Ok(serde_json::to_string_pretty(&json!({
        "amount": display(raw, decimals),
        "amount_raw": raw.to_string(),
        "transactions": [
            {"to": token.to_checksum(None), "value": "0", "data": hex_of(approveCall { spender: staking, amount: raw }.abi_encode()), "description": "approve AccessStaking to pull the revenue"},
            {"to": staking.to_checksum(None), "value": "0", "data": hex_of(notifyRevenueCall { amount: raw }.abi_encode()), "description": "pay the revenue in; it streams to stakers over the contract's period"},
        ],
        "note": "Unsigned. Submit both, in order, from the treasury multisig.",
    }))?)
}

const MAX_OPEN_CHALLENGES: usize = 10_000;
/// A failed stake read keeps the last known stake for this many recheck windows.
const STALE_GRACE_WINDOWS: u32 = 3;

#[derive(Debug, Clone, Deserialize)]
pub struct AccessConfig {
    /// JSON-RPC of the chain the staking contract lives on.
    pub rpc_url: String,
    pub chain_id: u64,
    pub staking_contract: String,
    /// Decimals of the staked access token, for `min_stake` and display.
    #[serde(default = "default_decimals")]
    pub token_decimals: u32,
    /// Shown in the message the wallet signs.
    #[serde(default = "default_domain")]
    pub domain: String,
    #[serde(default = "default_recheck")]
    pub recheck_secs: u64,
    #[serde(default = "default_challenge_ttl")]
    pub challenge_ttl_secs: u64,
    /// Where issued wallet keys (hashes only) persist across restarts.
    pub keys_path: Option<PathBuf>,
    pub tiers: Vec<TierConfig>,
}

fn default_decimals() -> u32 {
    18
}
fn default_domain() -> String {
    "arb-radar".to_owned()
}
fn default_recheck() -> u64 {
    300
}
fn default_challenge_ttl() -> u64 {
    300
}

#[derive(Debug, Clone, Deserialize)]
pub struct TierConfig {
    pub name: String,
    /// Minimum active stake in whole tokens (decimal string).
    pub min_stake: String,
    pub scopes: Vec<Scope>,
    pub requests_per_minute: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tier {
    pub name: String,
    #[serde(serialize_with = "as_string")]
    pub min_stake_raw: U256,
    pub min_stake: String,
    pub scopes: Vec<Scope>,
    pub requests_per_minute: u32,
}

fn as_string<S: serde::Serializer>(value: &U256, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

pub type StakeReader =
    Arc<dyn Fn(Address) -> Pin<Box<dyn Future<Output = Result<U256>> + Send>> + Send + Sync>;

/// `stakeOf(wallet)` through `eth_call` on the configured chain.
pub fn rpc_stake_reader(config: &AccessConfig) -> Result<StakeReader> {
    let rpc = EvmRpc::new(config.rpc_url.clone(), Duration::from_millis(100))?;
    let contract =
        Address::from_str(&config.staking_contract).context("access.staking_contract")?;
    Ok(Arc::new(move |wallet| {
        let rpc = rpc.clone();
        Box::pin(async move {
            let data = stakeOfCall { account: wallet }.abi_encode();
            let raw = rpc.call(&contract.to_string(), &data).await?;
            Ok(stakeOfCall::abi_decode_returns(&raw)?)
        })
    }))
}

struct Challenge {
    message: String,
    expires: Instant,
}

/// One issued wallet key as persisted (hash only, never the token).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalletKey {
    sha256: String,
    /// Checksummed address.
    wallet: String,
    issued_at_unix_ms: u64,
}

#[derive(Debug)]
pub enum AccessError {
    NoChallenge,
    BadSignature(String),
    BelowMinimum { stake: U256, minimum: U256 },
    StakeUnavailable(String),
}

impl AccessError {
    pub fn message(&self, decimals: u32) -> String {
        match self {
            Self::NoChallenge => {
                "no open challenge for this address (request one, then sign it before it expires)"
                    .to_owned()
            }
            Self::BadSignature(why) => format!("signature does not match the address: {why}"),
            Self::BelowMinimum { stake, minimum } => format!(
                "active stake {} is below the lowest tier ({}); stake more in the access contract",
                display(*stake, decimals),
                display(*minimum, decimals)
            ),
            Self::StakeUnavailable(why) => format!("cannot read stake right now: {why}"),
        }
    }
}

/// A wallet key's current entitlement.
pub struct Entitlement {
    pub key_id: String,
    pub scopes: HashSet<Scope>,
    pub requests_per_minute: u32,
}

pub struct Access {
    config: AccessConfig,
    tiers: Vec<Tier>,
    stake_of: StakeReader,
    challenges: Mutex<HashMap<Address, Challenge>>,
    keys: Mutex<HashMap<[u8; 32], (Address, WalletKey)>>,
    stakes: Mutex<HashMap<Address, (U256, Instant)>>,
}

impl Access {
    pub fn new(config: AccessConfig, stake_of: StakeReader) -> Result<Arc<Self>> {
        ensure!(
            !config.tiers.is_empty(),
            "access.tiers must define at least one tier"
        );
        ensure!(
            config.recheck_secs > 0,
            "access.recheck_secs must be positive"
        );
        Address::from_str(&config.staking_contract).context("access.staking_contract")?;
        let mut tiers = config
            .tiers
            .iter()
            .map(|tier| {
                ensure!(
                    tier.requests_per_minute > 0,
                    "tier {}: requests_per_minute must be positive",
                    tier.name
                );
                ensure!(
                    !tier.scopes.is_empty(),
                    "tier {}: needs at least one scope",
                    tier.name
                );
                let min_stake_raw = raw_amount(&tier.min_stake, config.token_decimals)
                    .with_context(|| format!("tier {}: min_stake", tier.name))?;
                ensure!(
                    min_stake_raw > U256::ZERO,
                    "tier {}: min_stake must be positive",
                    tier.name
                );
                Ok(Tier {
                    name: tier.name.clone(),
                    min_stake_raw,
                    min_stake: tier.min_stake.clone(),
                    scopes: tier.scopes.clone(),
                    requests_per_minute: tier.requests_per_minute,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        tiers.sort_by(|a, b| a.min_stake_raw.cmp(&b.min_stake_raw));
        let keys = match &config.keys_path {
            Some(path) => load_wallet_keys(path)?,
            None => HashMap::new(),
        };
        Ok(Arc::new(Self {
            config,
            tiers,
            stake_of,
            challenges: Mutex::new(HashMap::new()),
            keys: Mutex::new(keys),
            stakes: Mutex::new(HashMap::new()),
        }))
    }

    pub fn tiers(&self) -> &[Tier] {
        &self.tiers
    }

    pub fn decimals(&self) -> u32 {
        self.config.token_decimals
    }

    /// The highest tier `stake` meets.
    pub fn tier_for(&self, stake: U256) -> Option<&Tier> {
        self.tiers
            .iter()
            .rev()
            .find(|tier| stake >= tier.min_stake_raw)
    }

    /// Opens a challenge for `address`; the wallet signs `message` as-is.
    pub fn challenge(&self, address: Address) -> Result<Value> {
        let nonce = hex::encode(random_bytes::<16>()?);
        let ttl = self.config.challenge_ttl_secs;
        let message = format!(
            "{domain} API access\n\nSign to request an API key for the access tier your staked tokens qualify for. Signing is free and moves no funds.\n\nAddress: {address}\nChain ID: {chain}\nStaking contract: {contract}\nNonce: {nonce}\nValid for: {ttl} seconds",
            domain = self.config.domain,
            address = address.to_checksum(None),
            chain = self.config.chain_id,
            contract = self.config.staking_contract,
        );
        let mut challenges = lock(&self.challenges);
        challenges.retain(|_, challenge| challenge.expires > Instant::now());
        if challenges.len() >= MAX_OPEN_CHALLENGES {
            challenges.clear();
        }
        challenges.insert(
            address,
            Challenge {
                message: message.clone(),
                expires: Instant::now() + Duration::from_secs(ttl),
            },
        );
        Ok(
            json!({"address": address.to_checksum(None), "message": message, "expires_in_secs": ttl}),
        )
    }

    /// Verifies the signed challenge, reads the stake and issues a key. The token
    /// is returned once; only its SHA-256 is kept.
    pub async fn issue(
        &self,
        address: Address,
        signature: &str,
    ) -> std::result::Result<Value, AccessError> {
        let message = {
            let mut challenges = lock(&self.challenges);
            match challenges.remove(&address) {
                Some(challenge) if challenge.expires > Instant::now() => challenge.message,
                _ => return Err(AccessError::NoChallenge),
            }
        };
        let signature = Signature::from_str(signature.trim())
            .map_err(|error| AccessError::BadSignature(error.to_string()))?;
        let signer = signature
            .recover_address_from_msg(message.as_bytes())
            .map_err(|error| AccessError::BadSignature(error.to_string()))?;
        if signer != address {
            return Err(AccessError::BadSignature(format!("signed by {signer}")));
        }
        let stake = (self.stake_of)(address)
            .await
            .map_err(|error| AccessError::StakeUnavailable(format!("{error:#}")))?;
        lock(&self.stakes).insert(address, (stake, Instant::now()));
        let tier = self.tier_for(stake).ok_or(AccessError::BelowMinimum {
            stake,
            minimum: self.tiers[0].min_stake_raw,
        })?;
        let token = format!(
            "arbw_{}",
            hex::encode(
                random_bytes::<32>().map_err(|e| AccessError::StakeUnavailable(e.to_string()))?
            )
        );
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        {
            let mut current = lock(&self.keys);
            let mut keys = current.clone();
            keys.retain(|_, (wallet, _)| *wallet != address);
            keys.insert(
                hash,
                (
                    address,
                    WalletKey {
                        sha256: hex::encode(hash),
                        wallet: address.to_checksum(None),
                        issued_at_unix_ms: crate::radar::now_unix_ms(),
                    },
                ),
            );
            self.persist(&keys).map_err(|error| {
                AccessError::StakeUnavailable(format!("persisting wallet key: {error:#}"))
            })?;
            *current = keys;
        }
        Ok(json!({
            "token": token,
            "wallet": address.to_checksum(None),
            "tier": tier,
            "stake": display(stake, self.config.token_decimals),
            "recheck_secs": self.config.recheck_secs,
            "note": "Shown once. Send it as `Authorization: Bearer <token>`. Access follows your active stake: unstaking narrows or ends it within recheck_secs. A new key for this wallet revokes this one.",
        }))
    }

    /// The current entitlement of a wallet key, or `None` if the hash is not a
    /// wallet key. Re-reads the stake when the cached value is older than
    /// `recheck_secs`.
    pub async fn entitlement(
        &self,
        hash: &[u8; 32],
    ) -> Option<std::result::Result<Entitlement, AccessError>> {
        let wallet = lock(&self.keys).get(hash)?.0;
        Some(self.current(wallet).await)
    }

    async fn current(&self, wallet: Address) -> std::result::Result<Entitlement, AccessError> {
        let recheck = Duration::from_secs(self.config.recheck_secs);
        let cached = lock(&self.stakes).get(&wallet).copied();
        let stake = match cached {
            Some((stake, at)) if at.elapsed() < recheck => stake,
            _ => match (self.stake_of)(wallet).await {
                Ok(stake) => {
                    lock(&self.stakes).insert(wallet, (stake, Instant::now()));
                    stake
                }
                // A brief RPC outage keeps the last known stake; a long one denies.
                Err(_)
                    if cached
                        .is_some_and(|(_, at)| at.elapsed() < recheck * STALE_GRACE_WINDOWS) =>
                {
                    cached.expect("checked").0
                }
                Err(error) => return Err(AccessError::StakeUnavailable(format!("{error:#}"))),
            },
        };
        let tier = self.tier_for(stake).ok_or(AccessError::BelowMinimum {
            stake,
            minimum: self.tiers[0].min_stake_raw,
        })?;
        Ok(Entitlement {
            key_id: format!("wallet:{wallet}"),
            scopes: tier.scopes.iter().copied().collect(),
            requests_per_minute: tier.requests_per_minute,
        })
    }

    fn persist(&self, keys: &HashMap<[u8; 32], (Address, WalletKey)>) -> Result<()> {
        let Some(path) = &self.config.keys_path else {
            return Ok(());
        };
        let list: Vec<&WalletKey> = keys.values().map(|(_, key)| key).collect();
        let bytes = serde_json::to_vec_pretty(&list)?;
        let tmp = path.with_extension("tmp");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        std::io::Write::write_all(&mut file, &bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        fs::File::open(path.parent().unwrap_or_else(|| std::path::Path::new(".")))?.sync_all()?;
        Ok(())
    }
}

/// Issued wallet keys from `path`; a missing file means none issued yet.
fn load_wallet_keys(path: &std::path::Path) -> Result<HashMap<[u8; 32], (Address, WalletKey)>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    let stored: Vec<WalletKey> =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    stored
        .into_iter()
        .map(|key| {
            let hash: [u8; 32] = hex::decode(&key.sha256)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .with_context(|| format!("{}: bad sha256", path.display()))?;
            let wallet = Address::from_str(&key.wallet)
                .with_context(|| format!("{}: bad wallet {}", path.display(), key.wallet))?;
            Ok((hash, (wallet, key)))
        })
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes))
        .context("reading /dev/urandom")?;
    Ok(bytes)
}

/// Whole-token decimal string -> raw units. More decimals than the token has is an error.
pub fn raw_amount(text: &str, decimals: u32) -> Result<U256> {
    let value =
        Decimal::from_str(text.trim()).with_context(|| format!("{text} is not a number"))?;
    ensure!(value >= Decimal::ZERO, "{text} is negative");
    ensure!(
        value.scale() <= decimals,
        "{text} has more than {decimals} decimals"
    );
    let digits = value.mantissa().to_string();
    let scale = decimals - value.scale();
    Ok(U256::from_str(&digits)? * U256::from(10_u64).pow(U256::from(scale)))
}

/// Raw units -> whole-token decimal string (trailing zeros trimmed).
pub fn display(raw: U256, decimals: u32) -> String {
    let text = format!("{raw:0>width$}", width = decimals as usize + 1);
    let (whole, fraction) = text.split_at(text.len() - decimals as usize);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{fraction}")
    }
}

/// Test signer shared with the HTTP tests in server.rs.
#[cfg(test)]
pub(crate) mod test_wallet {
    use alloy_primitives::Address;

    // Anvil's first well-known development key (public test vector, holds nothing).
    const DEV_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";

    /// The dev wallet's address and its EIP-191 signature of `message`.
    pub(crate) fn sign(message: &str) -> (Address, String) {
        use k256::ecdsa::SigningKey;
        let key = SigningKey::from_slice(&hex::decode(DEV_KEY).unwrap()).unwrap();
        let address = Address::from_private_key(&key);
        let hash = alloy_primitives::eip191_hash_message(message.as_bytes());
        let (signature, recovery) = key.sign_prehash_recoverable(hash.as_slice()).unwrap();
        let mut bytes = signature.to_bytes().to_vec();
        bytes.push(27 + recovery.to_byte());
        (address, format!("0x{}", hex::encode(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(keys_path: Option<PathBuf>) -> AccessConfig {
        AccessConfig {
            rpc_url: "http://unused".to_owned(),
            chain_id: 4663,
            staking_contract: format!("{}", Address::repeat_byte(0x5a)),
            token_decimals: 18,
            domain: "arb-radar".to_owned(),
            recheck_secs: 300,
            challenge_ttl_secs: 300,
            keys_path,
            tiers: vec![
                TierConfig {
                    name: "pro".to_owned(),
                    min_stake: "10000".to_owned(),
                    scopes: vec![Scope::Read, Scope::Stream, Scope::Mcp],
                    requests_per_minute: 600,
                },
                TierConfig {
                    name: "basic".to_owned(),
                    min_stake: "1000".to_owned(),
                    scopes: vec![Scope::Read],
                    requests_per_minute: 60,
                },
            ],
        }
    }

    fn tokens(whole: u64) -> U256 {
        U256::from(whole) * U256::from(10_u64).pow(U256::from(18))
    }

    /// A stake reader backed by a shared map the test can change.
    fn reader(stakes: Arc<Mutex<HashMap<Address, U256>>>, calls: Arc<Mutex<u32>>) -> StakeReader {
        Arc::new(move |wallet| {
            let stakes = stakes.clone();
            let calls = calls.clone();
            Box::pin(async move {
                *lock(&calls) += 1;
                Ok(lock(&stakes).get(&wallet).copied().unwrap_or_default())
            })
        })
    }

    use test_wallet::sign;

    #[test]
    fn revenue_calldata_encodes_approve_then_notify() {
        let staking = format!("{}", Address::repeat_byte(0x5a));
        let token = format!("{}", Address::repeat_byte(0x55));
        let out: Value =
            serde_json::from_str(&revenue_calldata(&staking, &token, "1250.5", 6).unwrap())
                .unwrap();
        assert_eq!(out["amount_raw"], "1250500000");
        let approve = out["transactions"][0]["data"].as_str().unwrap();
        let notify = out["transactions"][1]["data"].as_str().unwrap();
        assert!(
            approve.starts_with("0x095ea7b3"),
            "approve(address,uint256)"
        );
        assert!(notify.starts_with(&format!("0x{}", hex::encode(notifyRevenueCall::SELECTOR))));
        assert!(revenue_calldata(&staking, &token, "0", 6).is_err());
    }

    #[test]
    fn amounts_round_trip_and_reject_excess_precision() {
        assert_eq!(raw_amount("1000", 18).unwrap(), tokens(1000));
        assert_eq!(raw_amount("0.5", 6).unwrap(), U256::from(500_000));
        assert!(
            raw_amount("0.0000001", 6).is_err(),
            "more decimals than the token has"
        );
        assert!(raw_amount("-1", 6).is_err());
        assert_eq!(
            display(
                tokens(1000) + U256::from(5) * U256::from(10_u64).pow(U256::from(17)),
                18
            ),
            "1000.5"
        );
        assert_eq!(display(U256::from(7), 6), "0.000007");
    }

    #[tokio::test]
    async fn a_signed_challenge_from_a_staked_wallet_gets_its_tier() {
        let stakes = Arc::new(Mutex::new(HashMap::new()));
        let calls = Arc::new(Mutex::new(0));
        let access = Access::new(config(None), reader(stakes.clone(), calls.clone())).unwrap();
        let (address, _) = sign("probe");
        lock(&stakes).insert(address, tokens(2_500));

        let challenge = access.challenge(address).unwrap();
        let message = challenge["message"].as_str().unwrap();
        assert!(message.contains("moves no funds") && message.contains("Chain ID: 4663"));
        let (_, signature) = sign(message);
        let issued = access.issue(address, &signature).await.unwrap();
        assert_eq!(
            issued["tier"]["name"], "basic",
            "2,500 meets basic (1,000) but not pro (10,000)"
        );
        assert_eq!(issued["stake"], "2500");

        let token = issued["token"].as_str().unwrap();
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let now = access.entitlement(&hash).await.unwrap().unwrap();
        assert_eq!(now.scopes, HashSet::from([Scope::Read]));
        assert_eq!(now.requests_per_minute, 60);

        // The challenge is single-use.
        assert!(matches!(
            access.issue(address, &signature).await,
            Err(AccessError::NoChallenge)
        ));
    }

    #[tokio::test]
    async fn wrong_signer_and_unstaked_wallets_are_refused() {
        let stakes = Arc::new(Mutex::new(HashMap::new()));
        let access = Access::new(
            config(None),
            reader(stakes.clone(), Arc::new(Mutex::new(0))),
        )
        .unwrap();
        let (signer, _) = sign("probe");
        let other = Address::repeat_byte(0x11);
        let challenge = access.challenge(other).unwrap();
        let (_, signature) = sign(challenge["message"].as_str().unwrap());
        assert!(
            matches!(
                access.issue(other, &signature).await,
                Err(AccessError::BadSignature(_))
            ),
            "a signature by someone else"
        );

        lock(&stakes).insert(signer, tokens(999));
        let challenge = access.challenge(signer).unwrap();
        let (_, signature) = sign(challenge["message"].as_str().unwrap());
        match access.issue(signer, &signature).await {
            Err(error @ AccessError::BelowMinimum { .. }) => assert!(error
                .message(18)
                .contains("999 is below the lowest tier (1000)")),
            other => panic!("expected BelowMinimum, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn access_follows_stake_after_the_recheck_window_and_new_keys_revoke_old_ones() {
        let stakes = Arc::new(Mutex::new(HashMap::new()));
        let calls = Arc::new(Mutex::new(0));
        let mut cfg = config(None);
        cfg.recheck_secs = 1;
        let access = Access::new(cfg, reader(stakes.clone(), calls.clone())).unwrap();
        let (address, _) = sign("probe");
        lock(&stakes).insert(address, tokens(20_000));
        let issue = || async {
            let challenge = access.challenge(address).unwrap();
            let (_, signature) = sign(challenge["message"].as_str().unwrap());
            let token = access.issue(address, &signature).await.unwrap()["token"]
                .as_str()
                .unwrap()
                .to_owned();
            let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
            hash
        };
        let first = issue().await;
        assert!(access
            .entitlement(&first)
            .await
            .unwrap()
            .unwrap()
            .scopes
            .contains(&Scope::Mcp));
        let reads = *lock(&calls);
        let _ = access.entitlement(&first).await;
        assert_eq!(
            *lock(&calls),
            reads,
            "within the window the cached stake is used"
        );

        // The wallet unstakes; after the window the key narrows, then stops.
        lock(&stakes).insert(address, tokens(1_000));
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        assert_eq!(
            access.entitlement(&first).await.unwrap().unwrap().scopes,
            HashSet::from([Scope::Read])
        );
        lock(&stakes).insert(address, U256::ZERO);
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        assert!(matches!(
            access.entitlement(&first).await.unwrap(),
            Err(AccessError::BelowMinimum { .. })
        ));

        lock(&stakes).insert(address, tokens(20_000));
        let second = issue().await;
        assert!(
            access.entitlement(&first).await.is_none(),
            "the earlier key is revoked"
        );
        assert!(access.entitlement(&second).await.is_some());
        assert!(
            access.entitlement(&[7; 32]).await.is_none(),
            "unknown hashes are not wallet keys"
        );
    }

    #[tokio::test]
    async fn wallet_keys_persist_as_hashes_across_restarts() {
        let dir = std::env::temp_dir().join(format!("arb-access-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wallet-keys.json");
        let _ = fs::remove_file(&path);
        let stakes = Arc::new(Mutex::new(HashMap::new()));
        let (address, _) = sign("probe");
        lock(&stakes).insert(address, tokens(1_000));
        let first = Access::new(
            config(Some(path.clone())),
            reader(stakes.clone(), Arc::new(Mutex::new(0))),
        )
        .unwrap();
        let challenge = first.challenge(address).unwrap();
        let (_, signature) = sign(challenge["message"].as_str().unwrap());
        let token = first.issue(address, &signature).await.unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let stored = fs::read_to_string(&path).unwrap();
        assert!(
            !stored.contains(&token),
            "the token itself is never written"
        );

        let restarted = Access::new(
            config(Some(path.clone())),
            reader(stakes, Arc::new(Mutex::new(0))),
        )
        .unwrap();
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        assert!(restarted.entitlement(&hash).await.unwrap().is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn failed_key_persistence_keeps_previous_key_valid() {
        let dir = std::env::temp_dir().join(format!("access-fail-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.json");
        let stakes = Arc::new(Mutex::new(HashMap::new()));
        let access = Access::new(
            config(Some(path.clone())),
            reader(stakes.clone(), Arc::new(Mutex::new(0))),
        )
        .unwrap();
        let (address, _) = sign("probe");
        lock(&stakes).insert(address, tokens(2_500));
        let challenge = access.challenge(address).unwrap();
        let (_, signature) = sign(challenge["message"].as_str().unwrap());
        let issued = access.issue(address, &signature).await.unwrap();
        let hash: [u8; 32] = Sha256::digest(issued["token"].as_str().unwrap().as_bytes()).into();
        // Make atomic replacement fail without touching the durable key file.
        fs::create_dir(path.with_extension("tmp")).unwrap();
        let challenge = access.challenge(address).unwrap();
        let (_, signature) = sign(challenge["message"].as_str().unwrap());
        assert!(access.issue(address, &signature).await.is_err());
        assert!(access.entitlement(&hash).await.unwrap().is_ok());
        let restarted =
            Access::new(config(Some(path)), reader(stakes, Arc::new(Mutex::new(0)))).unwrap();
        assert!(restarted.entitlement(&hash).await.unwrap().is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}
