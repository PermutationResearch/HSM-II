import assert from "node:assert/strict";
import { ROLES, parsePlatformContracts, trackedEntries, watchAssets, balanceCalls, readBalances, composeTreasuryReport } from "../platform-contracts.mjs";

const TOKEN = "0x" + "11".repeat(20), TREASURY = "0x" + "22".repeat(20), STAKING = "0x" + "33".repeat(20), NVDA = "0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec";

// Parsing is strict: unknown roles and bad addresses are errors, not guesses.
{
  assert.deepEqual(parsePlatformContracts(""), { contracts: new Map(), errors: [] });
  assert.deepEqual(parsePlatformContracts(undefined).errors, []);
  assert.equal(parsePlatformContracts("{nope").errors.length, 1);
  assert.equal(parsePlatformContracts("[]").errors.length, 1);
  const parsed = parsePlatformContracts(JSON.stringify({ token: TOKEN.toUpperCase().replace("0X", "0x"), treasury: TREASURY, staking: STAKING, oracle: TOKEN, keeper: "0x123" }));
  assert.deepEqual([...parsed.contracts.keys()], ["token", "treasury", "staking"]);
  assert.equal(parsed.contracts.get("token"), TOKEN, "addresses are lowercased");
  assert.deepEqual(parsed.errors, ['unknown role "oracle"', 'role "keeper" has an invalid address']);
  assert.ok(parsePlatformContracts({ treasury: TREASURY, staking: TREASURY }).errors[0].includes("share one address"));
}

const { contracts } = parsePlatformContracts({ token: TOKEN, treasury: TREASURY, staking: STAKING });

// Tracked wallets: every moving contract, never the token itself.
{
  const rows = trackedEntries(contracts);
  assert.deepEqual(rows.map((r) => r.handle), ["treasury", "staking"]);
  assert.equal(rows[0].display_name, ROLES.treasury.display_name);
  assert.equal(rows[0].followers, null);
}

// Watched assets: platform token first, then WATCH_ASSETS, deduplicated.
{
  assert.deepEqual(watchAssets(contracts, ` ${NVDA}, ${TOKEN}, junk ,`), [TOKEN, NVDA]);
  assert.deepEqual(watchAssets(new Map(), ""), []);
}

// Balance batch and its readback.
{
  const assets = watchAssets(contracts, NVDA);
  const calls = balanceCalls(contracts, assets);
  assert.equal(calls.length, 2 * 2 + 1, "two wallets x two assets + totalSupply");
  assert.equal(calls[0].params[0].to, TOKEN);
  assert.equal(calls[0].params[0].data, `0x70a08231${TREASURY.slice(2).padStart(64, "0")}`);
  assert.equal(calls.at(-1).kind, "supply");
  const results = calls.map((call, i) => ({ result: call.kind === "supply" ? "0x" + (98_000_000n * 10n ** 18n).toString(16) : i === 2 ? "0x" + (10_000_000n * 10n ** 18n).toString(16) : "0x0" }));
  results[1] = { error: { message: "execution reverted" } };
  const { balances, supply } = readBalances(calls, results);
  assert.equal(supply, 98_000_000n * 10n ** 18n);
  assert.equal(balances.get(`treasury:${TOKEN}`), 0n);
  assert.equal(balances.get(`treasury:${NVDA}`), null, "a failed call is null, not zero");
  assert.equal(balances.get(`staking:${TOKEN}`), 10_000_000n * 10n ** 18n);
  // rpcBatch hands back raw result strings in call order; the same readback applies.
  const raw = readBalances(calls, results.map((r) => r.result ?? null));
  assert.equal(raw.supply, supply);
  assert.equal(raw.balances.get(`treasury:${NVDA}`), null);
  assert.equal(raw.balances.get(`staking:${TOKEN}`), 10_000_000n * 10n ** 18n);

  const report = composeTreasuryReport({
    contracts, assets, balances, supply, blockNumber: 55_600_000, probe: "live", refreshedAt: 1_788_700_000,
    metadata: (asset) => (asset === TOKEN ? { symbol: "TAPE", decimals: 18 } : asset === NVDA ? { symbol: "NVDA", decimals: 18 } : null),
  });
  assert.equal(report.schema, "treasury/v1");
  assert.equal(report.configured, true);
  assert.equal(report.token.supply, 98_000_000);
  assert.deepEqual(report.staked, { raw: (10_000_000n * 10n ** 18n).toString(), amount: 10_000_000, share_pct: 10.2 });
  assert.equal(report.roles.treasury.holdings[1].amount, null, "unreadable balance stays null");
  assert.equal(report.roles.treasury.holdings[1].symbol, "NVDA");
  assert.equal(report.roles.staking.holdings[0].amount, 10_000_000);
  assert.equal(Object.keys(report.roles).length, 2);
}

// Unconfigured: an honest empty payload, not an error.
{
  const empty = composeTreasuryReport({ contracts: new Map(), probe: "disabled" });
  assert.equal(empty.configured, false);
  assert.equal(empty.token, null);
  assert.deepEqual(empty.staked, { raw: null, amount: null, share_pct: null });
  assert.deepEqual(empty.roles, {});
}
console.log("platform-contracts: strict parsing, tracked wallets, watched assets, balance batch readback, report composition passed");
