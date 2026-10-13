// Platform contracts on the tape. The token mechanism (TOKEN_MECHANISM.md)
// deploys a treasury, a fee vault, staking, a distributor, a redeemer and a
// vesting contract. Configured by address (`PLATFORM_CONTRACTS`, JSON of
// role -> address), each becomes a tracked wallet with a fixed handle, so
// every acquisition, settlement and fee sweep is a normal tape row, and
// `/api/treasury` reports their holdings in the watched assets. Nothing here
// signs, spends or custodies; balances are read-only `balanceOf` calls.
import { decimalAmount } from "./swap-legs.mjs";

export const ROLES = {
  token:       { handle: "platform-token", display_name: "Platform token", wallet: false },
  treasury:    { handle: "treasury",       display_name: "Community treasury", wallet: true },
  fee_vault:   { handle: "fee-vault",      display_name: "Fee vault (LP custody)", wallet: true },
  staking:     { handle: "staking",        display_name: "Staking", wallet: true },
  distributor: { handle: "distributor",    display_name: "Distributor", wallet: true },
  redeemer:    { handle: "redeemer",       display_name: "Redeemer", wallet: true },
  vesting:     { handle: "vesting",        display_name: "Team vesting", wallet: true },
  keeper:      { handle: "keeper",         display_name: "Treasury keeper", wallet: true },
};
const ADDRESS = /^0x[0-9a-f]{40}$/;

// `raw` is the PLATFORM_CONTRACTS value: a JSON object, or a JSON string of
// one. Unknown roles and malformed addresses are reported, never guessed.
export function parsePlatformContracts(raw) {
  const contracts = new Map();
  const errors = [];
  if (raw === undefined || raw === null || raw === "") return { contracts, errors };
  let object = raw;
  if (typeof raw === "string") {
    try { object = JSON.parse(raw); } catch (error) { return { contracts, errors: [`PLATFORM_CONTRACTS is not JSON: ${error.message}`] }; }
  }
  if (!object || typeof object !== "object" || Array.isArray(object)) return { contracts, errors: ["PLATFORM_CONTRACTS must be an object of role -> address"] };
  for (const [role, value] of Object.entries(object)) {
    if (!ROLES[role]) { errors.push(`unknown role "${role}"`); continue; }
    const address = String(value || "").toLowerCase();
    if (!ADDRESS.test(address)) { errors.push(`role "${role}" has an invalid address`); continue; }
    contracts.set(role, address);
  }
  const seen = new Map();
  for (const [role, address] of contracts) {
    if (seen.has(address)) errors.push(`roles "${seen.get(address)}" and "${role}" share one address`);
    seen.set(address, role);
  }
  return { contracts, errors };
}

// Tracked-wallet rows in the shape of data/traders.json, one per contract that
// moves tokens. The token contract itself is an asset, not a wallet.
export function trackedEntries(contracts) {
  const rows = [];
  for (const [role, address] of contracts) {
    if (!ROLES[role].wallet) continue;
    rows.push({
      address, handle: ROLES[role].handle, display_name: ROLES[role].display_name,
      followers: null, profile_url: null, platform_role: role,
    });
  }
  return rows;
}

// Assets whose balances are read for every tracked contract: the platform
// token first, then WATCH_ASSETS (comma-separated addresses), deduplicated.
export function watchAssets(contracts, raw) {
  const assets = [];
  const push = (value) => { const a = String(value || "").trim().toLowerCase(); if (ADDRESS.test(a) && !assets.includes(a)) assets.push(a); };
  if (contracts.has("token")) push(contracts.get("token"));
  for (const part of String(raw || "").split(",")) push(part);
  return assets;
}

// The eth_call batch that refreshes holdings: balanceOf(role, asset) for every
// pair, then totalSupply() of the platform token. Order is the parse order.
export function balanceCalls(contracts, assets) {
  const calls = [];
  for (const [role, address] of contracts) {
    if (!ROLES[role].wallet) continue;
    for (const asset of assets) {
      calls.push({ role, asset, method: "eth_call", params: [{ to: asset, data: `0x70a08231${address.slice(2).padStart(64, "0")}` }, "latest"] });
    }
  }
  if (contracts.has("token")) calls.push({ role: "token", asset: contracts.get("token"), kind: "supply", method: "eth_call", params: [{ to: contracts.get("token"), data: "0x18160ddd" }, "latest"] });
  return calls;
}

function word(hex) {
  try { return typeof hex === "string" && hex.length >= 3 ? BigInt(hex) : null; } catch { return null; }
}

// Pairs a batch's results back with its calls. Results are raw `result`
// values in call order (what rpcBatch returns) or JSON-RPC entries; missing
// or malformed results become null balances, never zeros.
export function readBalances(calls, results) {
  const balances = new Map();
  let supply = null;
  calls.forEach((call, index) => {
    const entry = results?.[index];
    const value = word(typeof entry === "string" ? entry : entry?.result);
    if (call.kind === "supply") supply = value;
    else balances.set(`${call.role}:${call.asset}`, value);
  });
  return { balances, supply };
}

// The /api/treasury payload. `metadata(asset)` returns { symbol, decimals }
// or null; `balances` is keyed `${role}:${asset}` with BigInt values.
export function composeTreasuryReport({ contracts, errors = [], assets = [], balances = new Map(), supply = null, metadata = () => null, blockNumber = null, probe = "unprobed", error = null, refreshedAt = null }) {
  const roles = {};
  for (const [role, address] of contracts) {
    if (!ROLES[role].wallet) continue;
    roles[role] = {
      address, handle: ROLES[role].handle, display_name: ROLES[role].display_name,
      holdings: assets.map((asset) => {
        const meta = metadata(asset);
        const raw = balances.get(`${role}:${asset}`) ?? null;
        const decimals = Number.isInteger(meta?.decimals) ? meta.decimals : null;
        return {
          asset, symbol: meta?.symbol ?? null, decimals,
          raw: raw === null ? null : raw.toString(),
          amount: raw === null || decimals === null ? null : decimalAmount(`0x${raw.toString(16)}`, decimals),
        };
      }),
    };
  }
  const token = contracts.get("token") ?? null;
  const tokenMeta = token ? metadata(token) : null;
  const tokenDecimals = Number.isInteger(tokenMeta?.decimals) ? tokenMeta.decimals : null;
  const stakedRaw = token && contracts.has("staking") ? balances.get(`staking:${token}`) ?? null : null;
  const scale = (raw) => (raw === null || tokenDecimals === null ? null : decimalAmount(`0x${raw.toString(16)}`, tokenDecimals));
  return {
    schema: "treasury/v1",
    configured: contracts.size > 0,
    probe,
    as_of_block: blockNumber,
    refreshed_at: refreshedAt,
    error,
    config_errors: errors,
    token: token ? { address: token, symbol: tokenMeta?.symbol ?? null, decimals: tokenDecimals, supply_raw: supply === null ? null : supply.toString(), supply: scale(supply) } : null,
    staked: {
      raw: stakedRaw === null ? null : stakedRaw.toString(),
      amount: scale(stakedRaw),
      share_pct: stakedRaw !== null && supply !== null && supply > 0n ? Number((stakedRaw * 10000n) / supply) / 100 : null,
    },
    assets,
    roles,
    note: "read-only balanceOf reads at the indexer's head block; every movement of these contracts is a tape row",
  };
}
