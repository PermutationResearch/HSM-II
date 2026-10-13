// Swap-leg pairing: turns the ERC-20 Transfer and DEX Swap logs of ONE
// transaction into legs, each "trader gave X and got Y from pool P".
//
// Two strategies, chosen per transaction:
//
// 1. Per Swap log (V2, concentrated V3, and Uniswap V4). A Swap log names
//    its pool and carries the exact base-unit amounts for both currencies.
//    Each delta is explained by the transfers that settled it with the
//    contract holding the pool's funds (the V2/V3 pool itself; the V4 PoolManager
//    singleton), by another swap in the same transaction (a route), by a
//    wrap/unwrap of native currency, or by a netted settlement shared with
//    other swaps. Currency ordering (currency0 < currency1) is the consistency
//    check. V4 needs this: every V4 pool shares one manager address, so the
//    transfer graph alone cross-pairs the legs of different pools.
//
// 2. Transfer topology for callers without a supported Swap log: two Transfers
//    moving different tokens in opposite directions between a
//    pool and one other address. Transfers that touch a per-log pool never go
//    through this path.

export const TRANSFER_TOPIC = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
// V2 Swap reports amount0In, amount1In, amount0Out and amount1Out.
export const V2_SWAP_TOPIC = "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822";
// Concentrated pools with two additional uint128 protocol-fee amounts.
export const CL_SWAP_EXTENDED_TOPIC = "0x19b47279256b2a23a1665c810c8d55a1758940ee09377d4f8d26497a3577dc83";
// V3 Swap(address indexed sender, address indexed recipient, int256 amount0,
//         int256 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24 tick)
// Deltas are the POOL's balance change: positive = the pool received.
export const V3_SWAP_TOPIC = "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67";
// V4 Swap(PoolId indexed id, address indexed sender, int128 amount0, int128 amount1,
//         uint160 sqrtPriceX96, uint128 liquidity, int24 tick, uint24 fee)
// Deltas are the CALLER's: negative = the caller paid the manager.
export const V4_SWAP_TOPIC = "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f";
export const ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";
export const V4_POOL_MANAGER = "0x8366a39cc670b4001a1121b8f6a443a643e40951";
const PER_LOG_VENUE = { [V2_SWAP_TOPIC]: "v2", [V3_SWAP_TOPIC]: "v3", [CL_SWAP_EXTENDED_TOPIC]: "v3", [V4_SWAP_TOPIC]: "v4" };

// Fee splits: a V4 hook may take part of a swap's output, so the manager pays
// the delta out as more than one transfer (router share + hook share). Up to
// three transfers may be combined to explain one delta; the search is cubic,
// so past this many unclaimed transfers of one token only singles are matched.
const MAX_SPLIT_CANDIDATES = 24;
// Netted settlement: one transfer settling several swaps' deltas of the same
// token. Sides are combined by subset sum, bounded so the search stays small.
const MAX_NETTED_SIDES = 16;

export function topicAddress(topic) {
  return topic && topic.length >= 42 ? `0x${topic.slice(-40)}`.toLowerCase() : null;
}

export function decimalAmount(rawHex, decimals) {
  if (!Number.isInteger(decimals) || decimals < 0 || decimals > 255) return null;
  try {
    const raw = BigInt(rawHex || "0x0");
    const divisor = 10n ** BigInt(decimals);
    const whole = raw / divisor;
    const fraction = (raw % divisor).toString().padStart(decimals, "0");
    return Number(`${whole}.${fraction || "0"}`);
  } catch {
    return null;
  }
}

function signedWord(hex) {
  let value = BigInt(`0x${hex}`);
  if (value >= (1n << 255n)) value -= (1n << 256n);
  return value;
}

function words(log, count) {
  const data = String(log?.data || "").slice(2);
  if (data.length < 64 * count) return null;
  return (index) => data.slice(index * 64, (index + 1) * 64);
}

// Decodes a V4 Swap log. Returns null for anything that is not one.
export function decodeV4Swap(log) {
  if (!log || log.topics?.[0] !== V4_SWAP_TOPIC || log.topics.length < 3
    || log.address?.toLowerCase() !== V4_POOL_MANAGER) return null;
  const word = words(log, 6);
  if (!word) return null;
  try {
    return {
      venue: "v4",
      poolId: log.topics[1].toLowerCase(),
      sender: topicAddress(log.topics[2]),
      amount0: signedWord(word(0)),
      amount1: signedWord(word(1)),
      sqrtPriceX96: BigInt(`0x${word(2)}`),
      liquidity: BigInt(`0x${word(3)}`),
      tick: Number(signedWord(word(4))),
      fee: Number(BigInt(`0x${word(5)}`)),
    };
  } catch {
    return null;
  }
}

// Decodes a V3 Swap log. Returns null for anything that is not one.
export function decodeV3Swap(log) {
  if (!log || ![V3_SWAP_TOPIC, CL_SWAP_EXTENDED_TOPIC].includes(log.topics?.[0]) || log.topics.length < 3) return null;
  const word = words(log, log.topics[0] === CL_SWAP_EXTENDED_TOPIC ? 7 : 5);
  if (!word) return null;
  try {
    return {
      venue: "v3",
      poolId: log.address.toLowerCase(),
      sender: topicAddress(log.topics[1]),
      recipient: topicAddress(log.topics[2]),
      amount0: signedWord(word(0)),
      amount1: signedWord(word(1)),
      sqrtPriceX96: BigInt(`0x${word(2)}`),
      liquidity: BigInt(`0x${word(3)}`),
      tick: Number(signedWord(word(4))),
    };
  } catch {
    return null;
  }
}

// V2 amounts are unsigned gross inputs/outputs, converted to the same pool
// balance convention as V3. Sender and recipient may be different addresses.
export function decodeV2Swap(log) {
  if (!log || log.topics?.[0] !== V2_SWAP_TOPIC || log.topics.length !== 3) return null;
  const word = words(log, 4);
  if (!word) return null;
  try {
    return {
      venue: "v2",
      poolId: log.address.toLowerCase(),
      sender: topicAddress(log.topics[1]),
      recipient: topicAddress(log.topics[2]),
      amount0: BigInt(`0x${word(0)}`) - BigInt(`0x${word(2)}`),
      amount1: BigInt(`0x${word(1)}`) - BigInt(`0x${word(3)}`),
    };
  } catch {
    return null;
  }
}

function transferEntry(log) {
  if (log.removed || !Array.isArray(log.topics) || log.topics.length < 3) return null;
  const from = topicAddress(log.topics[1]);
  const to = topicAddress(log.topics[2]);
  if (!from || !to || from === to) return null;
  let raw;
  try { raw = BigInt(log.data || "0x0"); } catch { return null; }
  if (raw <= 0n) return null;
  // A transfer between two pools explains one pool's output AND the other's
  // input, so each role is claimed separately.
  return { token: log.address.toLowerCase(), raw, from, to, log, claimedIn: false, claimedOut: false };
}

// The transfers of one token, in log order, whose base units sum to `target`:
// one transfer, else two, else three. Returns null when nothing explains it.
function explainDelta(entries, target) {
  for (const entry of entries) if (entry.raw === target) return [entry];
  if (entries.length > MAX_SPLIT_CANDIDATES) return null;
  for (let i = 0; i < entries.length; i += 1) {
    for (let j = i + 1; j < entries.length; j += 1) {
      if (entries[i].raw + entries[j].raw === target) return [entries[i], entries[j]];
    }
  }
  for (let i = 0; i < entries.length; i += 1) {
    for (let j = i + 1; j < entries.length; j += 1) {
      const partial = entries[i].raw + entries[j].raw;
      if (partial >= target) continue;
      for (let k = j + 1; k < entries.length; k += 1) {
        if (partial + entries[k].raw === target) return [entries[i], entries[j], entries[k]];
      }
    }
  }
  return null;
}

// Every token whose unclaimed transfers (in one role) can explain a delta.
function resolutions(entries, target, role) {
  const byToken = new Map();
  for (const entry of entries) {
    if (entry[role]) continue;
    if (!byToken.has(entry.token)) byToken.set(entry.token, []);
    byToken.get(entry.token).push(entry);
  }
  const found = [];
  for (const [token, list] of byToken) {
    const transfers = explainDelta(list, target);
    if (transfers) found.push({ token, transfers });
  }
  // Fewest transfers first, then earliest in the log.
  found.sort((a, b) => a.transfers.length - b.transfers.length
    || Number(a.transfers[0].log.logIndex) - Number(b.transfers[0].log.logIndex));
  return found;
}

function largest(transfers) {
  return transfers.reduce((best, entry) => (entry.raw > best.raw ? entry : best), transfers[0]);
}

function legSide(entry, decimalsFor, native = false) {
  const amount = decimalAmount(entry.log.data, decimalsFor(entry.token));
  if (amount === null || amount <= 0) return null;
  return { token: entry.token, amount, from: entry.from, to: entry.to, log: entry.log, native };
}

// A side with no transfer of its own (a native-currency delta, or a share of
// a netted settlement) is carried as a Transfer-shaped log built from the Swap
// delta, so the row still has exact base units; it is marked synthetic so
// nothing mistakes it for an observed event.
function syntheticSide(token, raw, from, to, baseLog, decimalsFor, { native = false, netted = false } = {}) {
  const data = `0x${raw.toString(16).padStart(64, "0")}`;
  const amount = decimalAmount(data, decimalsFor(token));
  if (amount === null || amount <= 0) return null;
  const pad = (address) => `0x${"0".repeat(24)}${address.slice(2)}`;
  return {
    token, amount, from, to, native, netted,
    log: { ...baseLog, address: token, topics: [TRANSFER_TOPIC, pad(from), pad(to)], data, synthetic: true },
  };
}

// Orders currency0 < currency1 by address. `known` is the other side's token
// (or null); returns whether `token` may sit at `index`.
function orderingAllows(token, index, known) {
  if (!known) return true;
  return index === 0 ? BigInt(token) < BigInt(known) : BigInt(token) > BigInt(known);
}

// Legs from V2, V3, and V4 Swap logs. See the file header for what explains a
// delta. Transfers explained by a swap are claimed (per role) so a later swap
// with an identical delta cannot reuse them. `stats` counts, per venue,
// `<venue>Swaps`, `<venue>Unmatched` (swaps that ended in no leg) and
// `<venue>Unscaled` (explained, but a token's decimals are unknown), plus
// v4Native, nettedLegs and cyclicRoutes. `nativePools` remembers V4 pools
// proven to hold native currency; `wrappedNative` names the chain's wrapped
// coin so a proven pool's native side can be synthesised.
export function perLogSwapLegs(transferLogs, swapLogs, decimalsFor, { wrappedNative = null, stats = null, nativePools = null } = {}) {
  const count = (key, by = 1) => { if (stats && by) stats[key] = (stats[key] ?? 0) + by; };
  const swaps = (swapLogs || [])
    .filter((log) => !log.removed && PER_LOG_VENUE[log.topics?.[0]])
    .sort((a, b) => Number(a.logIndex) - Number(b.logIndex));
  if (!swaps.length) return [];
  const wrapped = wrappedNative ? String(wrappedNative).toLowerCase() : null;
  const settlers = new Set(swaps.map((log) => log.address.toLowerCase()));

  const inbound = new Map();  // settler -> transfers paid INTO it
  const outbound = new Map(); // settler -> transfers taken OUT of it
  const mints = [];           // from the zero address: a wrap of native currency
  const burns = [];           // to the zero address: an unwrap
  for (const settler of settlers) { inbound.set(settler, []); outbound.set(settler, []); }
  for (const log of transferLogs || []) {
    const entry = transferEntry(log);
    if (!entry) continue;
    const toSettler = settlers.has(entry.to);
    const fromSettler = settlers.has(entry.from);
    if (toSettler) inbound.get(entry.to).push(entry);
    if (fromSettler) outbound.get(entry.from).push(entry);
    if (!toSettler && !fromSettler && entry.from === ZERO_ADDRESS) mints.push(entry);
    else if (!toSettler && !fromSettler && entry.to === ZERO_ADDRESS) burns.push(entry);
  }
  const claim = (side, role) => { for (const entry of side?.transfers ?? []) entry[role] = true; };

  // Pass 1: decode, and explain each side by transfers where possible.
  const states = [];
  for (const log of swaps) {
    const venueForTopic = PER_LOG_VENUE[log.topics[0]];
    const swap = venueForTopic === "v4" ? decodeV4Swap(log)
      : venueForTopic === "v2" ? decodeV2Swap(log) : decodeV3Swap(log);
    if (!swap) continue;
    const venue = swap.venue;
    count(`${venue}Swaps`);
    const amounts = [swap.amount0, swap.amount1];
    // V4 deltas are the caller's (paid < 0); V2/V3 are the pool's (paid > 0).
    const paidSign = venue === "v4" ? -1n : 1n;
    const inputIndex = amounts.findIndex((amount) => amount * paidSign > 0n);
    const outputIndex = amounts.findIndex((amount) => amount * paidSign < 0n);
    // A swap moves one currency in and the other out; anything else (a no-op,
    // or two deltas with the same sign) is not a leg.
    if (inputIndex === -1 || outputIndex === -1) { count(`${venue}Unmatched`); continue; }
    const settler = log.address.toLowerCase();
    const abs = (value) => (value < 0n ? -value : value);
    const state = {
      log, swap, venue, settler,
      input: { index: inputIndex, amount: abs(amounts[inputIndex]), side: null },
      output: { index: outputIndex, amount: abs(amounts[outputIndex]), side: null },
      next: null, prev: null,
    };
    const paid = resolutions(inbound.get(settler), state.input.amount, "claimedIn");
    const taken = resolutions(outbound.get(settler), state.output.amount, "claimedOut");
    let chosen = null;
    for (const gave of paid) {
      for (const got of taken) {
        if (gave.token === got.token) continue;
        // currency0 < currency1 by address: a pairing that violates that is a
        // coincidence of amounts, not this pool's swap.
        if (!orderingAllows(gave.token, inputIndex, got.token)) continue;
        chosen = { gave, got };
        break;
      }
      if (chosen) break;
    }
    if (chosen) {
      state.input.side = { kind: "erc20", ...chosen.gave };
      state.output.side = { kind: "erc20", ...chosen.got };
    } else {
      // One side at most: a route's intermediate side has no transfer of its
      // own, and a native side has none either.
      if (paid.length && (inputIndex === 1 || !taken.length)) state.input.side = { kind: "erc20", ...paid[0] };
      if (taken.length && (outputIndex === 1 || !paid.length)) state.output.side = { kind: "erc20", ...taken[0] };
    }
    claim(state.input.side, "claimedIn");
    claim(state.output.side, "claimedOut");
    states.push(state);
  }

  // Pass 2: chain swaps into routes. Either the same transfer explains one
  // swap's output and the next swap's input (pool to pool, or manager to
  // pool), or, under V4 flash accounting, an unexplained output delta of one
  // swap cancels an unexplained input delta of another in the same manager:
  // the intermediate currency never left it.
  for (const from of states) {
    if (from.next) continue;
    const link = (to) => { from.next = to; to.prev = from; };
    // The output may be split (router share + hook fee); the next pool's
    // input is whichever of those transfers it received.
    if (from.output.side?.transfers?.length) {
      const shared = new Set(from.output.side.transfers);
      const to = states.find((candidate) => candidate !== from && !candidate.prev
        && candidate.input.side?.transfers?.some((entry) => shared.has(entry)));
      if (to) { link(to); continue; }
    }
    if (!from.output.side && from.venue === "v4") {
      const to = states.find((candidate) => candidate !== from && !candidate.input.side && !candidate.prev
        && candidate.settler === from.settler && candidate.input.amount === from.output.amount);
      if (to) link(to);
    }
  }
  const open = (state) => (!state.input.side && !state.prev) || (!state.output.side && !state.next);
  const knownToken = (state, end) => (end === state.input ? state.output.side?.token : state.input.side?.token) ?? null;

  // Pass 3: native sides (V4 only; V3 holds wrapped coins as ERC-20).
  // Evidence is a wrap/unwrap of the exact amount, or elimination: the
  // manager settled nothing else in that direction and no other swap in the
  // transaction has a side left open, so nothing but native currency can have
  // paid or received that delta. A pool proven either way is remembered; a
  // remembered pool's side may be synthesised.
  for (const state of states) {
    if (state.venue !== "v4") continue;
    const end = state.input.index === 0 ? state.input : state.output;
    if (end.side || (end === state.input ? state.prev : state.next)) continue;
    const isInput = end === state.input;
    const wraps = resolutions(isInput ? burns : mints, end.amount, isInput ? "claimedOut" : "claimedIn")
      .filter((resolution) => !wrapped || resolution.token === wrapped);
    const nothingElseSettled = (isInput ? inbound : outbound).get(state.settler)
      .every((entry) => entry[isInput ? "claimedIn" : "claimedOut"]);
    const unresolvedElsewhere = states.some((other) => other !== state && open(other));
    if (wraps.length) {
      end.side = { kind: "wrap", ...wraps[0] };
      claim(wraps[0], isInput ? "claimedOut" : "claimedIn");
      nativePools?.add(state.swap.poolId);
    } else if (nothingElseSettled && !unresolvedElsewhere) {
      nativePools?.add(state.swap.poolId);
      if (wrapped) end.side = { kind: "synthetic", token: wrapped, raw: end.amount };
    } else if (wrapped && nativePools?.has(state.swap.poolId)) {
      end.side = { kind: "synthetic", token: wrapped, raw: end.amount };
    }
  }

  // Pass 4: netted settlement. One unclaimed transfer with a settler explains
  // several open sides of the same token at once: inputs count toward an
  // inbound transfer, outputs against it (and the reverse for outbound).
  for (const settler of settlers) {
    const openSides = [];
    for (const state of states) {
      if (state.settler !== settler) continue;
      if (!state.input.side && !state.prev) openSides.push({ state, end: state.input, sign: 1n });
      if (!state.output.side && !state.next) openSides.push({ state, end: state.output, sign: -1n });
    }
    if (!openSides.length) continue;
    for (const [role, entries, direction] of [["claimedIn", inbound.get(settler), 1n], ["claimedOut", outbound.get(settler), -1n]]) {
      for (const entry of entries) {
        if (entry[role]) continue;
        const candidates = openSides.filter(({ state, end }) => !end.side
          && orderingAllows(entry.token, end.index, knownToken(state, end))
          && knownToken(state, end) !== entry.token);
        if (!candidates.length || candidates.length > MAX_NETTED_SIDES) continue;
        let best = null;
        for (let mask = 1; mask < (1 << candidates.length); mask += 1) {
          let sum = 0n, size = 0;
          for (let bit = 0; bit < candidates.length; bit += 1) if (mask & (1 << bit)) { sum += candidates[bit].sign * candidates[bit].end.amount; size += 1; }
          if (sum * direction !== entry.raw) continue;
          if (!best || size < best.size) best = { mask, size };
        }
        if (!best) continue;
        entry[role] = true;
        for (let bit = 0; bit < candidates.length; bit += 1) {
          if (!(best.mask & (1 << bit))) continue;
          const { end } = candidates[bit];
          end.side = { kind: "netted", token: entry.token, raw: end.amount, shared: entry };
        }
      }
    }
  }

  // Emit one leg per route: from a swap with no predecessor, through its
  // chain, to the last swap's output.
  const legs = [];
  for (const first of states) {
    if (first.prev) continue;
    const chain = [first];
    while (chain[chain.length - 1].next) chain.push(chain[chain.length - 1].next);
    const last = chain[chain.length - 1];
    const countAll = (suffix) => { for (const state of chain) count(`${state.venue}${suffix}`); };
    if (!first.input.side || !last.output.side) { countAll("Unmatched"); continue; }
    const gaveSide = first.input.side, gotSide = last.output.side;
    // The trader-facing transfers: the one that paid the input and the output
    // share that came back to that payer (the rest of a split is a fee).
    const gaveEntry = gaveSide.transfers ? largest(gaveSide.transfers) : null;
    const trader = gaveEntry?.from
      ?? gaveSide.shared?.from
      ?? (gotSide.transfers ? (gotSide.transfers.find((entry) => entry.to === first.swap.sender) ?? largest(gotSide.transfers)).to : null)
      ?? gotSide.shared?.to
      ?? first.swap.sender;
    const gotEntry = gotSide.transfers
      ? gotSide.transfers.find((entry) => entry.to === trader) ?? largest(gotSide.transfers)
      : null;
    const flags = (side) => ({ native: side.kind === "synthetic" || side.kind === "wrap", netted: side.kind === "netted" });
    const gave = gaveEntry
      ? legSide(gaveEntry, decimalsFor, gaveSide.kind === "wrap")
      : syntheticSide(gaveSide.token, gaveSide.raw, trader, first.settler, first.log, decimalsFor, flags(gaveSide));
    const got = gotEntry
      ? legSide(gotEntry, decimalsFor, gotSide.kind === "wrap")
      : syntheticSide(gotSide.token, gotSide.raw, last.settler, trader, last.log, decimalsFor, flags(gotSide));
    if (!gave || !got) { countAll("Unscaled"); continue; }
    // A route that ends in the currency it started with is a cyclic
    // arbitrage: nothing was bought or sold, so it is no row.
    if (gave.token === got.token) { count("cyclicRoutes"); continue; }
    const native = gaveSide.kind !== "erc20" && gaveSide.kind !== "netted" || gotSide.kind !== "erc20" && gotSide.kind !== "netted";
    const netted = gaveSide.kind === "netted" || gotSide.kind === "netted";
    if (native) count("v4Native");
    if (netted) count("nettedLegs");
    legs.push({
      pool: first.settler,
      // A route lists every pool it crossed, first to last.
      pool_id: chain.map((state) => state.swap.poolId).join("+"),
      hops: chain.length,
      venues: [...new Set(chain.map((state) => state.venue))],
      trader,
      gave,
      got,
      log: first.log,
      native,
      netted,
      // Output transfers that went elsewhere (hook fees); `got.amount` is the
      // trader's share, not the pool's full delta.
      fee_transfers: (gotSide.transfers?.length ?? 1) - 1,
    });
  }
  return legs;
}

// Kept for callers that only feed V4 logs.
export const v4SwapLegs = perLogSwapLegs;

// Transfer-topology pairing: reciprocal transfers of different tokens between
// the same two addresses, one of which is a pool. `pools` is the set of
// Swap-log addresses; it tells the pool side of a pair from the trader side.
export function transferTopologyLegs(logs, pools, decimalsFor) {
  const edges = new Map();
  for (const log of logs) {
    const from = topicAddress(log.topics[1]);
    const to = topicAddress(log.topics[2]);
    if (!from || !to) continue;
    const token = log.address.toLowerCase();
    const amount = decimalAmount(log.data, decimalsFor(token));
    if (amount === null || amount <= 0) continue;
    const key = `${from}|${to}`;
    if (!edges.has(key)) edges.set(key, []);
    edges.get(key).push({ token, amount, from, to, log });
  }

  const legs = [];
  const seen = new Set();
  for (const [key, forward] of edges) {
    const [a, b] = key.split("|");
    const back = edges.get(`${b}|${a}`);
    if (!back) continue;
    const pairKey = [a, b].sort().join("|");
    if (seen.has(pairKey)) continue;
    seen.add(pairKey);

    const pool = pools.has(a) ? a : pools.has(b) ? b : null;
    // Neither endpoint is a pool: this is a hop (a router forwarding a wallet's
    // proceeds, a wrapper), not an exchange. Its orientation cannot be told and
    // the exchange itself is already a leg against the pool. See the OZZY
    // receipt fixture: the router forwards 1,735.81 USDG to the wallet.
    if (!pool) continue;
    const trader = pool === a ? b : a;
    for (const sent of forward) {
      for (const received of back) {
        if (sent.token === received.token) continue;
        // `sent` leaves address a and `received` arrives at a, so from a's
        // perspective a gave `sent` and got `received`.
        const traderGave = trader === a ? sent : received;
        const traderGot = trader === a ? received : sent;
        legs.push({ pool, trader, gave: traderGave, got: traderGot, log: sent.log });
      }
    }
  }
  return legs;
}

// All legs of one transaction. V2, V3, and V4 legs come from their Swap logs; every
// other transfer goes through the topology heuristic, minus those that touched
// a per-log pool, which the heuristic would mis-pair.
export function swapLegs(transferLogs, swapLogs, pools, decimalsFor, options = {}) {
  const transfers = (transferLogs || []).filter((log) => !log.removed && Array.isArray(log.topics) && log.topics.length >= 3);
  const perLog = (swapLogs || []).filter((log) => !log.removed && PER_LOG_VENUE[log.topics?.[0]]);
  if (!perLog.length) return transferTopologyLegs(transfers, pools, decimalsFor);

  const settlers = new Set(perLog.map((log) => log.address.toLowerCase()));
  const legs = perLogSwapLegs(transfers, perLog, decimalsFor, options);
  const rest = transfers.filter((log) => {
    const from = topicAddress(log.topics[1]);
    const to = topicAddress(log.topics[2]);
    return !settlers.has(from) && !settlers.has(to);
  });
  return [...legs, ...transferTopologyLegs(rest, pools, decimalsFor)];
}
