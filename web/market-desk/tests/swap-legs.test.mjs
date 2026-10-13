import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import {
  TRANSFER_TOPIC, V3_SWAP_TOPIC, V4_SWAP_TOPIC, decodeV3Swap, decodeV4Swap, perLogSwapLegs, swapLegs, topicAddress, transferTopologyLegs, v4SwapLegs,
} from "../swap-legs.mjs";

const OZZY = "0xd85c0c5f5a81a1527bb90f225ceacfbcb590c7d9";
const USDG = "0x5fc5360d0400a0fd4f2af552add042d716f1d168";
const WETH = "0x0bd7d308f8e1639fab988df18a8011f41eacad73";
const ROUTER = "0x39b38686a19836ac10162c490e4558e120cbbe5f";
const MANAGER = "0x8366a39cc670b4001a1121b8f6a443a643e40951";
const CANONICAL_POOL = "0x57d7dea3be";
const decimals = new Map([[OZZY, 18], [USDG, 6], [WETH, 18]]);
const decimalsFor = (token) => decimals.get(token) ?? null;

const receipt = JSON.parse(readFileSync(new URL("./fixtures/ozzy-sell-0x467f2fc5.receipt.json", import.meta.url), "utf8"));
const transfers = receipt.logs.filter((log) => log.topics[0] === TRANSFER_TOPIC);
const swaps = receipt.logs.filter((log) => log.topics[0] === V4_SWAP_TOPIC);
assert.equal(swaps.length, 5, "fixture carries the five v4 Swap logs");

// Decoding: amount0 is the USDG delta the manager owes (positive), amount1 the
// OZZY delta the router owes (negative, int128 sign-extended).
{
  const canonical = decodeV4Swap(swaps.find((log) => log.topics[1].startsWith(CANONICAL_POOL)));
  assert.equal(canonical.sender, ROUTER);
  assert.equal(canonical.amount0, 1110511336n);
  assert.equal(canonical.amount1, -385323342248749454734459n);
  assert.equal(decodeV4Swap(transfers[0]), null, "a Transfer is not a Swap");
}

// Per-swap pairing: four USDG pools produce four ERC-20 legs. The fifth pool
// (currency0 = native) paid out ETH, which has no Transfer; the router wrapped
// exactly that amount (WETH minted from the zero address, log 0x49), and that
// wrap is the leg's output side.
{
  const stats = {};
  const legs = v4SwapLegs(transfers, swaps, decimalsFor, { stats });
  assert.equal(legs.length, 5, `expected five v4 legs, got ${legs.length}`);
  assert.deepEqual(stats, { v4Swaps: 5, v4Native: 1 }, "counters: five swaps, one native, none unmatched");
  for (const leg of legs) {
    assert.equal(leg.pool, MANAGER);
    assert.equal(leg.trader, ROUTER);
    assert.equal(leg.gave.token, OZZY, "every leg sells OZZY");
    assert.equal(leg.log.topics[0], V4_SWAP_TOPIC, "the leg is keyed by its Swap log");
  }
  const native = legs.find((leg) => leg.native);
  assert.ok(native.pool_id.startsWith("0xd802b463"), "the ETH pool");
  assert.equal(native.got.token, WETH);
  assert.equal(native.got.amount, Number("0.052257472027127352"));
  assert.equal(native.got.log.logIndex, "0x49", "the wrap transfer is the observed side");
  assert.equal(native.got.native, true);
  assert.equal(native.gave.native, false);
  assert.equal(native.gave.amount, Number("46234.387181186681453995"));
  assert.equal(legs.filter((leg) => leg.got.token === USDG).length, 4);
  const canonical = legs.find((leg) => leg.pool_id.startsWith(CANONICAL_POOL));
  assert.ok(canonical, "canonical pool leg present");
  assert.equal(canonical.gave.amount, Number("385323.342248749454734459"));
  // The manager's 1,110.51 USDG delta was split: 1,088.30 to the router and
  // 22.21 to the hook. The trader's leg is the router's share.
  assert.equal(canonical.got.amount, 1088.30111);
  assert.equal(canonical.fee_transfers, 1);
  assert.equal(canonical.got.log.logIndex, "0x53");
  const realised = canonical.got.amount / canonical.gave.amount;
  assert.ok(Math.abs(realised - 0.002824) < 0.00001, `realised ${realised}`);
  // No leg pairs the 1,088.30 USDG with another pool's OZZY.
  for (const leg of legs) {
    if (leg === canonical) continue;
    assert.notEqual(leg.got.log.logIndex, "0x53", `leg ${leg.pool_id} reused the canonical USDG transfer`);
  }
}

// Composition: no transfer pair without a pool endpoint becomes a leg. The
// router's WETH/USDG hop (0x58/0x59, counterparty emits no Swap log we track)
// and the wallet<->router pair (616,458 OZZY against the forwarded 1,735.81
// USDG, logs 0x46/0x5b) are hops: their orientation cannot be told and the
// exchange is already a leg against the pool.
{
  const legs = swapLegs(transfers, swaps, new Set([MANAGER]), decimalsFor);
  assert.equal(legs.length, 5, `five v4 legs and nothing else, got ${legs.length}`);
  assert.ok(legs.every((leg) => leg.pool_id), "every leg is keyed by a Swap log");
}

// A pool that emits a tracked Swap log keeps its topology leg beside v4 legs.
{
  const hop = topicAddress(transfers.find((log) => log.logIndex === "0x58").topics[2]);
  assert.ok(hop.startsWith("0xa8020ecb"));
  const legs = swapLegs(transfers, swaps, new Set([MANAGER, hop]), decimalsFor);
  const topology = legs.filter((leg) => !leg.pool_id);
  assert.equal(topology.length, 1, "the WETH/USDG hop pairs once its counterparty is a known pool");
  assert.equal(topology[0].pool, hop);
  assert.equal(topology[0].trader, ROUTER);
  assert.equal(topology[0].gave.token, WETH, "the router gave WETH to the pool");
  assert.equal(topology[0].got.token, USDG);
}

// Without any V4 Swap log the topology heuristic is the whole answer.
{
  const pools = new Set([MANAGER]);
  const legs = swapLegs(transfers, [], pools, decimalsFor);
  assert.deepEqual(legs, transferTopologyLegs(transfers, pools, decimalsFor));
  assert.ok(legs.length > 4, "the heuristic cross-pairs the manager's transfers (the bug this module fixes)");
  assert.ok(legs.every((leg) => leg.pool === MANAGER), "and never pairs the wallet hop");
}

// Synthetic: currency ordering rejects a coincidental amount match.
const word = (value) => {
  const v = value < 0n ? (1n << 256n) + value : value;
  return v.toString(16).padStart(64, "0");
};
const swapLog = ({ logIndex, amount0, amount1, pool = "0x" + "11".repeat(32) }) => ({
  address: MANAGER, logIndex, transactionHash: "0xtx", removed: false,
  topics: [V4_SWAP_TOPIC, pool, `0x${"0".repeat(24)}${ROUTER.slice(2)}`],
  data: `0x${word(amount0)}${word(amount1)}${word(0n)}${word(0n)}${word(0n)}${word(0n)}`,
});
const transferLog = ({ logIndex, token, from, to, raw }) => ({
  address: token, logIndex, transactionHash: "0xtx", removed: false,
  topics: [TRANSFER_TOPIC, `0x${"0".repeat(24)}${from.slice(2)}`, `0x${"0".repeat(24)}${to.slice(2)}`],
  data: `0x${raw.toString(16).padStart(64, "0")}`,
});
{
  // USDG (0x5fc5…) < OZZY (0xd85c…): USDG must be currency0. A swap claiming
  // OZZY in at index 0 and USDG out at index 1 contradicts the ordering.
  const logs = [
    transferLog({ logIndex: "0x1", token: OZZY, from: ROUTER, to: MANAGER, raw: 1000n * 10n ** 18n }),
    transferLog({ logIndex: "0x2", token: USDG, from: MANAGER, to: ROUTER, raw: 5n * 10n ** 6n }),
  ];
  const wrong = swapLog({ logIndex: "0x0", amount0: -(1000n * 10n ** 18n), amount1: 5n * 10n ** 6n });
  assert.equal(v4SwapLegs(logs, [wrong], decimalsFor).length, 0, "ordering violation yields no leg");
  const right = swapLog({ logIndex: "0x0", amount0: 5n * 10n ** 6n, amount1: -(1000n * 10n ** 18n) });
  const [leg] = v4SwapLegs(logs, [right], decimalsFor);
  assert.equal(leg.gave.token, OZZY);
  assert.equal(leg.got.amount, 5);
}

// Synthetic: two swaps with identical deltas each claim their own transfers.
{
  const pool = (n) => "0x" + n.toString(16).padStart(64, "0");
  const raw = 7n * 10n ** 18n;
  const logs = [
    transferLog({ logIndex: "0x1", token: OZZY, from: ROUTER, to: MANAGER, raw }),
    transferLog({ logIndex: "0x2", token: USDG, from: MANAGER, to: ROUTER, raw: 1n }),
    transferLog({ logIndex: "0x4", token: OZZY, from: ROUTER, to: MANAGER, raw }),
    transferLog({ logIndex: "0x5", token: USDG, from: MANAGER, to: ROUTER, raw: 1n }),
  ];
  const legs = v4SwapLegs(logs, [
    swapLog({ logIndex: "0x0", amount0: 1n, amount1: -raw, pool: pool(1) }),
    swapLog({ logIndex: "0x3", amount0: 1n, amount1: -raw, pool: pool(2) }),
  ], decimalsFor);
  assert.equal(legs.length, 2);
  assert.notEqual(legs[0].gave.log.logIndex, legs[1].gave.log.logIndex, "each swap claimed a distinct transfer");
}

// A token without known decimals produces no leg, but still claims its transfers.
{
  const stats = {};
  const legs = v4SwapLegs(transfers, swaps, (token) => (token === OZZY ? null : decimalsFor(token)), { stats });
  assert.equal(legs.length, 0);
  assert.equal(stats.v4Unscaled, 5);
}

// Native side without an observed wrap. In this receipt every other manager
// transfer is claimed by the four USDG swaps and no swap has a side left to
// chain with, so elimination still proves the ETH pool native: without a
// wrapped coin the side cannot be scaled (unmatched, counted, pool learned);
// with one it is synthesised from the delta and marked synthetic.
{
  const withoutWrap = transfers.filter((log) => log.logIndex !== "0x49");
  const stats = {}; const learnedByElimination = new Set();
  const legs = v4SwapLegs(withoutWrap, swaps, decimalsFor, { stats, nativePools: learnedByElimination });
  assert.equal(legs.length, 4);
  assert.deepEqual(stats, { v4Swaps: 5, v4Unmatched: 1 }, "the ETH pool's swap is unmatched and says so");
  const ethPool = swaps.find((log) => log.topics[1].startsWith("0xd802b463")).topics[1].toLowerCase();
  assert.deepEqual([...learnedByElimination], [ethPool], "proven native by elimination");

  // The wrap proves the pool directly; the set remembers it.
  const nativePools = new Set();
  v4SwapLegs(transfers, swaps, decimalsFor, { nativePools });
  assert.deepEqual([...nativePools], [ethPool], "the ETH pool is learned from its wrap");

  const synthetic = {};
  const withCoin = v4SwapLegs(withoutWrap, swaps, decimalsFor, { wrappedNative: WETH, stats: synthetic, nativePools: new Set() });
  assert.equal(withCoin.length, 5);
  assert.deepEqual(synthetic, { v4Swaps: 5, v4Native: 1 });
  const leg = withCoin.find((l) => l.native);
  assert.equal(leg.got.token, WETH);
  assert.equal(leg.got.amount, Number("0.052257472027127352"));
  assert.equal(leg.got.log.synthetic, true);
  assert.equal(leg.got.log.data, `0x${(52257472027127352n).toString(16).padStart(64, "0")}`);
  assert.equal(leg.got.log.logIndex, leg.log.logIndex, "keyed by the Swap log");
  assert.equal(leg.trader, ROUTER);
  // A wrap of a different token with the same amount is not the native side
  // once the wrapped coin is named.
  const decoy = withoutWrap.concat([{ ...transfers.find((log) => log.logIndex === "0x49"), address: OZZY, logIndex: "0x99" }]);
  const decoyLegs = v4SwapLegs(decoy, swaps, decimalsFor, { wrappedNative: WETH, nativePools });
  assert.equal(decoyLegs.find((l) => l.native).got.log.synthetic, true, "decoy mint ignored");
}

// Native by elimination: a lone swap paid in currency0 with no wrap, and the
// manager received no ERC-20 at all in the transaction. Only native currency
// can have settled it. The pool is learned; without a wrapped coin the row
// still cannot be scaled, with one it is synthesised.
{
  const HOOK = "0xe5e702641ea86f4ae6cc3cdaed2b886f976be044";
  const out = 461774224713034399068432n, fee = 9235484494260687981368n;
  const logs = [
    transferLog({ logIndex: "0x42", token: OZZY, from: MANAGER, to: HOOK, raw: fee }),
    transferLog({ logIndex: "0x44", token: OZZY, from: MANAGER, to: ROUTER, raw: out - fee }),
  ];
  const swap = swapLog({ logIndex: "0x41", amount0: -98010000000000000n, amount1: out, pool: "0x" + "98".repeat(32) });
  const pools = new Set(); const stats = {};
  assert.equal(v4SwapLegs(logs, [swap], decimalsFor, { stats, nativePools: pools }).length, 0, "no wrapped coin: nothing to scale");
  assert.deepEqual(stats, { v4Swaps: 1, v4Unmatched: 1 });
  assert.deepEqual([...pools], ["0x" + "98".repeat(32)], "the pool is still learned as native");
  const withCoin = {};
  const [leg] = v4SwapLegs(logs, [swap], decimalsFor, { wrappedNative: WETH, stats: withCoin, nativePools: new Set() });
  assert.deepEqual(withCoin, { v4Swaps: 1, v4Native: 1 });
  assert.equal(leg.gave.token, WETH);
  assert.equal(leg.gave.amount, 0.09801);
  assert.equal(leg.gave.log.synthetic, true);
  assert.equal(leg.got.token, OZZY);
  assert.equal(leg.got.log.logIndex, "0x44", "the router's share, not the hook's");
  assert.equal(leg.trader, ROUTER);
  // Elimination needs the whole transaction settled: another swap with an
  // unexplained side could be the real counterpart, so nothing is inferred.
  const stray = swapLog({ logIndex: "0x50", amount0: 5n, amount1: -6n, pool: "0x" + "77".repeat(32) });
  const guarded = {}; const learned = new Set();
  assert.equal(v4SwapLegs(logs, [swap, stray], decimalsFor, { wrappedNative: WETH, stats: guarded, nativePools: learned }).length, 0);
  assert.equal(learned.size, 0, "nothing learned from an ambiguous transaction");
  assert.equal(guarded.v4Unmatched, 2);
}

// A route back into its own currency (X -> Y -> X) is arbitrage, not a trade.
{
  const raw = 5n * 10n ** 18n;
  const p1 = "0x" + "a1".repeat(32), p2 = "0x" + "a2".repeat(32);
  const logs = [
    transferLog({ logIndex: "0x1", token: OZZY, from: ROUTER, to: MANAGER, raw }),
    transferLog({ logIndex: "0x4", token: OZZY, from: MANAGER, to: ROUTER, raw: raw + 1n }),
  ];
  const stats = {};
  // OZZY (0xd85c) is currency1 in both pools; the intermediate (unknown, lower
  // address) is currency0 and nets inside the manager.
  const legs = v4SwapLegs(logs, [
    swapLog({ logIndex: "0x0", amount0: 7n, amount1: -raw, pool: p1 }),
    swapLog({ logIndex: "0x2", amount0: -7n, amount1: raw + 1n, pool: p2 }),
  ], decimalsFor, { stats });
  assert.equal(legs.length, 0, "no row for a cyclic route");
  assert.deepEqual(stats, { v4Swaps: 2, cyclicRoutes: 1 });
}

// Flash-accounted route: USDG -> intermediate -> QQQ across two v4 pools in
// one transaction. The intermediate never leaves the manager, so it has no
// Transfer; its output delta in the first swap cancels its input delta in the
// second. The two swaps chain into one leg from USDG paid to QQQ received.
// Before this rule the unexplained currency0 was mistaken for native currency
// and a 298,816 WETH side was synthesised (a $741M row).
{
  const QQQ = "0xd5f387916bd3c2da3ed6ea8ae4e1c9e35b38f43a";
  const route = JSON.parse(readFileSync(new URL("./fixtures/qqq-route-0xe0ea9832.events.json", import.meta.url), "utf8"));
  const routeTransfers = route.logs.filter((log) => log.topics[0] === TRANSFER_TOPIC);
  const routeSwaps = route.logs.filter((log) => log.topics[0] === V4_SWAP_TOPIC);
  assert.equal(routeSwaps.length, 2);
  const qqq = routeTransfers.find((log) => log.logIndex === "0x4d").address.toLowerCase();
  assert.equal(qqq.slice(0, 10), QQQ.slice(0, 10));
  const routeDecimals = (token) => (token === qqq ? 18 : decimalsFor(token));
  const stats = {};
  const legs = v4SwapLegs(routeTransfers, routeSwaps, routeDecimals, { wrappedNative: WETH, stats, nativePools: new Set() });
  assert.equal(legs.length, 1, `one route leg, got ${legs.length}`);
  assert.deepEqual(stats, { v4Swaps: 2 }, "both swaps explained, nothing native, nothing unmatched");
  const [leg] = legs;
  assert.equal(leg.hops, 2);
  assert.equal(leg.gave.token, USDG);
  assert.equal(leg.gave.amount, 9.198853);
  assert.equal(leg.got.token, qqq);
  assert.equal(leg.got.log.logIndex, "0x4d", "the router's share, not the hook's");
  assert.equal(leg.got.amount, Number("0.013504759569819475"));
  assert.equal(leg.native, false);
  assert.equal(leg.pool_id, `${routeSwaps[0].topics[1].toLowerCase()}+${routeSwaps[1].topics[1].toLowerCase()}`);
  assert.equal(leg.log.logIndex, routeSwaps[0].logIndex, "keyed by the route's first swap");

  // The same transaction also carries a V3 Swap: the router sent the QQQ it
  // took from the manager straight into a V3 pool for USDG. V3 deltas are the
  // pool's balance change (received > 0), and the pool address is the settler.
  const v3 = route.logs.find((log) => log.topics[0] === V3_SWAP_TOPIC);
  const decoded = decodeV3Swap(v3);
  assert.equal(decoded.venue, "v3");
  assert.equal(decoded.poolId, v3.address.toLowerCase());
  assert.equal(decoded.amount1, 13641171282645934n - 136411712826459n, "QQQ paid into the pool (router's share of the manager's delta)");
  assert.equal(decoded.amount0, -9720346n, "USDG paid out by the pool");
  assert.equal(decodeV3Swap(routeSwaps[0]), null);
  const v3Only = {};
  const v3Legs = perLogSwapLegs(routeTransfers, [v3], routeDecimals, { stats: v3Only });
  assert.equal(v3Legs.length, 1);
  assert.deepEqual(v3Only, { v3Swaps: 1 });
  assert.equal(v3Legs[0].gave.token, qqq);
  assert.equal(v3Legs[0].got.token, USDG);
  assert.equal(v3Legs[0].got.amount, 9.720346);
  assert.equal(v3Legs[0].pool_id, v3.address.toLowerCase());
  assert.deepEqual(v3Legs[0].venues, ["v3"]);

  // All three swaps together: USDG -> X -> QQQ (v4, flash accounted) -> USDG
  // (v3, the manager-to-pool transfer explains both ends). The route returns
  // to USDG, so it is arbitrage and no row.
  const all = {};
  const whole = perLogSwapLegs(routeTransfers, [...routeSwaps, v3], routeDecimals, { stats: all });
  assert.equal(whole.length, 0, "a USDG -> ... -> USDG route is cyclic");
  assert.deepEqual(all, { v4Swaps: 2, v3Swaps: 1, cyclicRoutes: 1 });
}

// Netted settlement: two swaps in different pools both paid in USDG, and the
// router settled the manager ONCE for the sum. Neither delta matches a
// transfer on its own; together they match the single transfer, and each leg
// carries its own delta as a synthetic, netted side.
{
  const p1 = "0x" + "b1".repeat(32), p2 = "0x" + "b2".repeat(32);
  const ozzyA = 1000n * 10n ** 18n, ozzyB = 2500n * 10n ** 18n;
  const logs = [
    transferLog({ logIndex: "0x1", token: USDG, from: ROUTER, to: MANAGER, raw: 10_000000n }),
    transferLog({ logIndex: "0x3", token: OZZY, from: MANAGER, to: ROUTER, raw: ozzyA }),
    transferLog({ logIndex: "0x5", token: OZZY, from: MANAGER, to: ROUTER, raw: ozzyB }),
  ];
  const swapsNetted = [
    swapLog({ logIndex: "0x2", amount0: -4_000000n, amount1: ozzyA, pool: p1 }),
    swapLog({ logIndex: "0x4", amount0: -6_000000n, amount1: ozzyB, pool: p2 }),
  ];
  const stats = {};
  const legs = perLogSwapLegs(logs, swapsNetted, decimalsFor, { stats });
  assert.equal(legs.length, 2, `two netted legs, got ${legs.length}`);
  assert.deepEqual(stats, { v4Swaps: 2, nettedLegs: 2 });
  for (const leg of legs) {
    assert.equal(leg.netted, true);
    assert.equal(leg.native, false);
    assert.equal(leg.gave.token, USDG);
    assert.equal(leg.gave.log.synthetic, true, "the side is the swap's own delta, not the shared transfer");
    assert.equal(leg.got.token, OZZY);
    assert.equal(leg.trader, ROUTER);
  }
  assert.deepEqual(legs.map((leg) => leg.gave.amount), [4, 6]);
  assert.deepEqual(legs.map((leg) => leg.got.amount), [1000, 2500]);
  // A transfer that sums to nothing open stays unclaimed and the swaps unmatched.
  const wrongSum = perLogSwapLegs([{ ...logs[0], data: `0x${(11_000000n).toString(16).padStart(64, "0")}` }, logs[1], logs[2]], swapsNetted, decimalsFor, { stats: {} });
  assert.equal(wrongSum.length, 0);
}

console.log("swap-legs fixture assertions passed");

const V2_TOPIC = "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822";
const EXTENDED_TOPIC = "0x19b47279256b2a23a1665c810c8d55a1758940ee09377d4f8d26497a3577dc83";
const pairAddress = "0x" + "12".repeat(20);
const recipientAddress = "0x" + "34".repeat(20);
const indexedAddress = (address) => `0x${"0".repeat(24)}${address.slice(2)}`;
const pairSwap = (topic, amounts, pool = pairAddress, recipient = recipientAddress) => ({
  address: pool, transactionHash: "0xtx", logIndex: "0x3",
  topics: [topic, indexedAddress(ROUTER), indexedAddress(recipient)],
  data: `0x${amounts.map(word).join("")}`,
});
const routedPairTransfers = () => [
  transferLog({ logIndex: "0x1", token: USDG, from: ROUTER, to: pairAddress, raw: 10_000000n }),
  transferLog({ logIndex: "0x2", token: OZZY, from: pairAddress, to: recipientAddress, raw: 20n * 10n ** 18n }),
];

test("V2 swap pairs separate payer and recipient and retains the pool identity", () => {
  const swap = pairSwap(V2_TOPIC, [10_000000n, 0n, 0n, 20n * 10n ** 18n]);
  const stats = {};
  const legs = swapLegs(routedPairTransfers(), [swap], new Set([pairAddress]), decimalsFor, { stats });
  assert.equal(legs.length, 1, "a router can pay while the wallet receives the output");
  const [leg] = legs;
  assert.equal(leg.pool_id, pairAddress);
  assert.equal(leg.trader, ROUTER, "payer is an inferred counterparty, not the recipient wallet");
  assert.equal(leg.got.to, recipientAddress);
  assert.equal(leg.gave.amount, 10);
  assert.equal(leg.got.amount, 20);
  assert.equal(leg.log, swap, "the swap event identifies the leg");
  assert.deepEqual(leg.venues, ["v2"]);
  assert.deepEqual(stats, { v2Swaps: 1 });
});

test("extended concentrated Swap decodes amounts and routed settlement", () => {
  const swap = pairSwap(EXTENDED_TOPIC, [10_000000n, -(20n * 10n ** 18n), 1n, 2n, -3n, 4n, 5n]);
  const decoded = decodeV3Swap(swap);
  assert.ok(decoded, "the deployed seven-word concentrated Swap is recognized");
  assert.equal(decoded.amount0, 10_000000n);
  assert.equal(decoded.amount1, -(20n * 10n ** 18n));
  assert.equal(decoded.tick, -3);
  const [leg] = swapLegs(routedPairTransfers(), [swap], new Set([pairAddress]), decimalsFor);
  assert.equal(leg.pool_id, pairAddress);
  assert.equal(leg.gave.amount, 10);
  assert.equal(leg.got.amount, 20);
  assert.deepEqual(leg.venues, ["v3"]);
});

test("positive sub-eight-decimal output survives scaling with exact raw evidence", () => {
  const logs = routedPairTransfers();
  logs[1] = transferLog({ logIndex: "0x2", token: OZZY, from: pairAddress, to: recipientAddress, raw: 1n });
  const swap = pairSwap(V3_SWAP_TOPIC, [10_000000n, -1n, 1n, 2n, 0n]);
  const legs = swapLegs(logs, [swap], new Set([pairAddress]), decimalsFor);
  assert.equal(legs.length, 1, "positive base units must not be rounded to zero before admission");
  assert.equal(legs[0].got.amount, 1e-18);
  assert.equal(BigInt(legs[0].got.log.data), 1n);
});

test("forged V4 emitter cannot create a leg or teach a native pool", () => {
  const forged = { ...swapLog({ logIndex: "0x2", amount0: -1n, amount1: 20n * 10n ** 18n }), address: pairAddress };
  const nativePools = new Set();
  const logs = [transferLog({ logIndex: "0x1", token: OZZY, from: pairAddress, to: ROUTER, raw: 20n * 10n ** 18n })];
  const legs = perLogSwapLegs(logs, [forged], decimalsFor, { wrappedNative: WETH, nativePools });
  assert.equal(legs.length, 0, "copied V4 topics do not authenticate a manager");
  assert.equal(nativePools.size, 0, "untrusted emitter cannot poison pool identity memory");
  assert.equal(decodeV4Swap(forged), null);
});

test("V2 pool-to-pool settlement collapses into one routed leg", () => {
  const secondPool = "0x" + "56".repeat(20);
  const logs = [
    transferLog({ logIndex: "0x1", token: USDG, from: ROUTER, to: pairAddress, raw: 10_000000n }),
    transferLog({ logIndex: "0x2", token: OZZY, from: pairAddress, to: secondPool, raw: 20n * 10n ** 18n }),
    transferLog({ logIndex: "0x4", token: WETH, from: secondPool, to: recipientAddress, raw: 2n * 10n ** 18n }),
  ];
  const first = pairSwap(V2_TOPIC, [10_000000n, 0n, 0n, 20n * 10n ** 18n], pairAddress, secondPool);
  const second = { ...pairSwap(V2_TOPIC, [0n, 20n * 10n ** 18n, 2n * 10n ** 18n, 0n], secondPool), logIndex: "0x5" };
  const stats = {};
  const legs = swapLegs(logs, [first, second], new Set([pairAddress, secondPool]), decimalsFor, { stats });
  assert.equal(legs.length, 1, "intermediate pool transfer links both swaps without a second trade");
  assert.equal(legs[0].pool_id, `${pairAddress}+${secondPool}`);
  assert.equal(legs[0].hops, 2);
  assert.equal(legs[0].gave.token, USDG);
  assert.equal(legs[0].got.token, WETH);
  assert.equal(legs[0].got.to, recipientAddress);
  assert.deepEqual(stats, { v2Swaps: 2 });
});
