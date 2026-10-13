// Regression: Robinhood Chain tx 0x467f2fc5… (block 55379726) sold OZZY against
// the Uniswap v4 PoolManager in five pools in one transaction. The capture DB
// recorded price 0.023539 by pairing the 1,088.30 USDG leg of pool 0x57d7dea3…
// with the 46,234.39 OZZY leg of pool 0xd802b463…; the receipt shows that USDG
// belongs to the 385,323.34 OZZY leg (realised 0.002824 USDG/OZZY). See
// RECON/dd-2026-09-05/ozzy/artifacts/sell-proof.json.
import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";

process.env.RPC_DISABLED = "1";
process.env.RPC_WS_URL = "";
process.env.CAPTURE_DB_PATH = "";
process.env.ISSUER_REGISTRY_PATH = "";
process.env.PORT = "0";
const { tradesFromLogs, rememberMetadata, DECODER_VERSION, sampler } = await import("../server.mjs");

const OZZY = "0xd85c0c5f5a81a1527bb90f225ceacfbcb590c7d9";
const USDG = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
const WETH = "0x0bd7d308f8e1639fab988df18a8011f41eacad73";
const TRANSFER_TOPIC = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
const SWAP_TOPICS = new Set([
  "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822",
  "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67",
  "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f",
]);

// Resolved metadata as the live resolver would have cached it; USDG matches the
// default trusted anchor (symbol + decimals) so it is the dollar side.
rememberMetadata(OZZY, { symbol: "OZZY", name: "Ozzy", decimals: 18, resolved: true });
rememberMetadata(USDG, { symbol: "USDG", name: "Global Dollar", decimals: 6, resolved: true });
rememberMetadata(WETH, { symbol: "WETH", name: "WETH", decimals: 18, resolved: true });

const receipt = JSON.parse(readFileSync(new URL("./fixtures/ozzy-sell-0x467f2fc5.receipt.json", import.meta.url), "utf8"));
const transfers = receipt.logs.filter((log) => log.topics[0] === TRANSFER_TOPIC);
const swaps = receipt.logs.filter((log) => SWAP_TOPICS.has(log.topics[0]));
const blockNumber = Number(receipt.blockNumber);
assert.equal(blockNumber, 55379726);

const fills = tradesFromLogs(blockNumber, { ts: 1788637413, estimated: false }, transfers, swaps, new Map([[receipt.transactionHash, receipt.from]]));

const ozzy = fills.filter((fill) => fill.token === OZZY);
assert.equal(ozzy.length, 1, `one OZZY row per transaction, got ${ozzy.length}: ${JSON.stringify(ozzy.map((f) => [f.side, f.price]))}`);
const [sell] = ozzy;
assert.equal(sell.side, "sell", "the wallet sold; the forwarded-proceeds hop must not appear as a buy");
assert.equal(sell.decoder_version, DECODER_VERSION);
assert.ok(sell.pool_id.startsWith("0x57d7dea3be"), "the row names its pool, not just the shared manager");
assert.equal(sell.counterparty, "0x8366a39cc670b4001a1121b8f6a443a643e40951");
assert.equal(sell.quote_token, USDG);
assert.equal(sell.priced, "anchor");
assert.ok(Math.abs(sell.price - 0.002824) < 0.00001, `OZZY priced at ${sell.price}, expected ~0.00282 (bug: 0.023539)`);
// The row is the canonical-pool leg: 385,323.34 OZZY for the router's 1,088.30 USDG.
assert.equal(sell.amount_raw, "385323342248749454734459");
assert.equal(sell.quote_amount_raw, "1088301110");
assert.equal(sell.usd, 1088.30111);
assert.equal(sell.wallet, receipt.from);
assert.equal(sell.venue, "v4");

// The ETH pool: the manager paid native currency, the router wrapped it. That
// leg is OZZY given for WETH got, shown from the far-from-dollar side as a WETH
// buy quoted in OZZY, priced one hop through OZZY's USDG legs in this block.
const weth = fills.filter((fill) => fill.token === WETH);
assert.equal(weth.length, 1, `one WETH row, got ${weth.length}`);
assert.equal(weth[0].side, "buy");
assert.equal(weth[0].quote_token, OZZY);
assert.equal(weth[0].amount_raw, "52257472027127352");
assert.equal(weth[0].priced, "direct");
assert.ok(weth[0].flags.includes("NATIVE"), `flags ${weth[0].flags}`);
assert.ok(weth[0].pool_id.startsWith("0xd802b463"));
assert.ok(Math.abs(weth[0].price - 2480) < 40, `WETH at ${weth[0].price} via OZZY`);
// The router's WETH/USDG hop at 0xa802 emits no Swap log we track: with no
// pool endpoint its orientation is unknowable, so it is no row.
assert.equal(weth[0].quote_amount_raw, "46234387181186681453995", "the WETH row is the pool leg, not the hop");
assert.equal(fills.length, 2, `exactly two rows for the transaction, got ${fills.length}`);
assert.equal(sampler.v4Swaps, 5);
assert.equal(sampler.v4Native, 1);
assert.equal(sampler.v4Unmatched, 0);

// A flash-accounted route (USDG -> intermediate -> QQQ, two v4 pools, the
// intermediate never transferred) is one row: QQQ bought for 9.20 USDG.
{
  const route = JSON.parse(readFileSync(new URL("./fixtures/qqq-route-0xe0ea9832.events.json", import.meta.url), "utf8"));
  const qqq = route.logs.find((log) => log.logIndex === "0x4d").address.toLowerCase();
  rememberMetadata(qqq, { symbol: "QQQ", name: "QQQ • Robinhood Token", decimals: 18, resolved: true });
  const routeTransfers = route.logs.filter((log) => log.topics[0] === TRANSFER_TOPIC);
  const v4Only = route.logs.filter((log) => log.topics[0] === "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f");
  const rows = tradesFromLogs(Number(route.blockNumber), { ts: 1788656000, estimated: false }, routeTransfers, v4Only);
  const qqqRows = rows.filter((fill) => fill.token === qqq);
  assert.equal(qqqRows.length, 1, `one QQQ row, got ${qqqRows.length}: ${JSON.stringify(rows.map((f) => [f.symbol, f.side, f.usd]))}`);
  const [row] = qqqRows;
  assert.equal(row.side, "buy");
  assert.equal(row.quote_token, USDG);
  assert.equal(row.usd, 9.198853);
  assert.equal(row.amount_raw, "13504759569819475");
  assert.ok(Math.abs(row.price - 681.16) < 0.5, `QQQ at ${row.price}`);
  assert.ok(row.pool_id.includes("+"), "a route names every pool it crossed");
  assert.ok(!row.flags.includes("NATIVE"));
  assert.equal(sampler.v4Unmatched, 0, "a route is explained, not unmatched");

  // With the transaction's V3 swap included the route closes back on USDG
  // (bought QQQ in v4, sold it in v3): arbitrage, no row, counted.
  const cyclicBefore = sampler.cyclicRoutes;
  const allVenues = tradesFromLogs(Number(route.blockNumber), { ts: 1788656000, estimated: false }, routeTransfers, route.logs.filter((log) => SWAP_TOPICS.has(log.topics[0])));
  assert.equal(allVenues.filter((fill) => fill.token === qqq).length, 0, "the closed route is not a trade");
  assert.equal(sampler.cyclicRoutes, cyclicBefore + 1);
  assert.equal(sampler.v3Swaps, 1);
  assert.equal(sampler.v3Unmatched ?? 0, 0);
}

console.log("trades-from-logs fixture assertions passed");

// These routed swaps send output directly to a different wallet. The transaction
// sender remains explicitly attributed; the quote and pool identity survive.
const word = (n) => BigInt.asUintN(256, n).toString(16).padStart(64, "0");
const indexAddress = (address) => `0x${"0".repeat(24)}${address.slice(2)}`;
const pair = "0x" + "12".repeat(20), payer = "0x" + "34".repeat(20), recipient = "0x" + "56".repeat(20);
for (const [venue, topic, words] of [
  ["v2", "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822", [10_000000n, 0n, 0n, 20n * 10n ** 18n]],
  ["v3", "0x19b47279256b2a23a1665c810c8d55a1758940ee09377d4f8d26497a3577dc83", [10_000000n, -(20n * 10n ** 18n), 1n, 2n, 0n, 0n, 0n]],
]) {
  test(`${venue} routed fill preserves quote, raw amounts, pool and sender`, () => {
    const tx = `0x${(venue === "v2" ? "22" : "33").repeat(32)}`;
    const transfer = (token, from, to, amount, index) => ({ address: token, transactionHash: tx, logIndex: index,
      topics: [TRANSFER_TOPIC, indexAddress(from), indexAddress(to)], data: `0x${word(amount)}` });
    const logs = [transfer(USDG, payer, pair, 10_000000n, "0x1"), transfer(OZZY, pair, recipient, 20n * 10n ** 18n, "0x2")];
    const swap = { address: pair, transactionHash: tx, logIndex: "0x3",
      topics: [topic, indexAddress(payer), indexAddress(recipient)], data: `0x${words.map(word).join("")}` };
    const rows = tradesFromLogs(blockNumber + 1, { ts: 1788656001, estimated: false }, logs, [swap], new Map([[tx, payer]]));
    assert.equal(rows.length, 1, "routed swap is admitted as one fill");
    assert.equal(rows[0].pool_id, pair);
    assert.equal(rows[0].venue, venue);
    assert.equal(rows[0].side, "buy");
    assert.equal(rows[0].usd, 10);
    assert.equal(rows[0].price, 0.5);
    assert.equal(rows[0].amount_raw, "20000000000000000000");
    assert.equal(rows[0].quote_amount_raw, "10000000");
    assert.equal(rows[0].wallet, payer);
    assert.equal(rows[0].wallet_source, "tx-sender");
  });
}
