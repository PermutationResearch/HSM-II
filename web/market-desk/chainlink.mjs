import { authenticatedIssuer } from './official-stocks.mjs';
// Chainlink supplies reference prices, never observed execution prices.
// Issuer identity requires Robinhood's official chain/address directory.
// uiMultiplier()/oraclePaused() check interface compatibility and current pause
// state only; any copycat can implement them. Oracle rounds retain event-time
// provenance and heartbeat staleness independently of issuer identity.

import { toBigInt, scaleUnits } from "./lossless.mjs";

// Selectors verified against a self-checked keccak-256 (transfer = a9059cbb).
export const SELECTORS = Object.freeze({
  latestRoundData: "0xfeaf968c",
  getRoundData: "0x9a6fc8f5",
  decimals: "0x313ce567",
  description: "0x7284e416",
  uiMultiplier: "0xa60bf13d",
  oraclePaused: "0x7706ba52",
});

const MASK64 = (1n << 64n) - 1n;
const WORD = /.{64}/g;

export function loadFeedRegistry(document) {
  const feeds = Array.isArray(document) ? document : document?.feeds;
  if (!Array.isArray(feeds)) throw new TypeError("feed registry must be an array or {feeds:[...]}");
  const byProxy = new Map();
  const byBase = new Map();
  for (const feed of feeds) {
    const proxy = String(feed.proxy || feed.proxyAddress || "").toLowerCase();
    if (!/^0x[0-9a-f]{40}$/.test(proxy)) continue;
    const entry = {
      proxy,
      base: String(feed.base || feed.docs?.baseAsset || "").toUpperCase(),
      name: feed.name ?? null,
      decimals: Number(feed.decimals),
      heartbeat: Number(feed.heartbeat),
      deviation: feed.deviation ?? feed.threshold ?? null,
    };
    byProxy.set(proxy, entry);
    if (entry.base) byBase.set(entry.base, entry);
  }
  return { byProxy, byBase, size: byProxy.size };
}

export function splitRoundId(roundId) {
  const id = toBigInt(roundId, "roundId");
  return { phase: id >> 64n, aggregatorRound: id & MASK64 };
}

export function joinRoundId(phase, aggregatorRound) {
  return (toBigInt(phase) << 64n) | (toBigInt(aggregatorRound) & MASK64);
}

export function decodeRound(hex) {
  if (typeof hex !== "string" || hex.length < 2 + 5 * 64) return null;
  const words = hex.slice(2).match(WORD);
  if (!words || words.length < 5) return null;
  const [roundId, answer, startedAt, updatedAt, answeredInRound] = words.map((w) => BigInt(`0x${w}`));
  // int256 answer: two's complement.
  const signed = answer >= (1n << 255n) ? answer - (1n << 256n) : answer;
  return { roundId, answer: signed, startedAt, updatedAt, answeredInRound };
}

// Chainlink's own guidance: validate a positive answer and a real update time.
// Observed on this chain: round 0 returns zeros and round 1 of a phase can be
// junk (a $36B answer), so "the call returned" is not evidence of a price.
export function isValidRound(round) {
  return Boolean(round) && round.answer > 0n && round.updatedAt > 0n && round.answeredInRound >= round.roundId;
}

function encodeGetRound(roundId) {
  return SELECTORS.getRoundData + toBigInt(roundId).toString(16).padStart(64, "0");
}

async function call(rpc, to, data) {
  try {
    const result = await rpc("eth_call", [{ to, data }, "latest"]);
    return typeof result === "string" && result !== "0x" ? result : null;
  } catch {
    return null;
  }
}

export async function readLatestRound(rpc, proxy) {
  const hex = await call(rpc, proxy, SELECTORS.latestRoundData);
  return hex ? decodeRound(hex) : null;
}

export async function readRound(rpc, proxy, roundId) {
  const hex = await call(rpc, proxy, encodeGetRound(roundId));
  return hex ? decodeRound(hex) : null;
}

// Historical round at or immediately before `timestamp` (seconds). Walks back
// from the latest round within the current phase, skipping structurally invalid
// rounds, bounded by maxSteps so a bad feed cannot burn the RPC budget.
//
// Two semantic gates, because "the call returned a positive number" is not a
// price. Observed live on this feed: round 1 of the phase answers $36,291,999,999.
//   - stale-at-event-time: the candidate's updatedAt is more than the feed's
//     heartbeat before the event. Chainlink republishes at least every
//     heartbeat, so a valid feed always has a round within that window; a gap
//     larger than it means the feed was not live for this event.
//   - implausible-jump: the candidate differs from the next-later valid round
//     by more than maxJump (x or 1/x). Catches junk initial rounds that happen
//     to fall inside the heartbeat window.
// Returns { round, reason, steps }; round is null unless reason is "ok".
export async function findRoundAt(rpc, feed, timestamp, { maxSteps = 64, cache = null, maxAge = null, maxJump = 50 } = {}) {
  const proxy = String(feed?.proxy || "").toLowerCase();
  if (!/^0x[0-9a-f]{40}$/.test(proxy)) throw new TypeError("feed.proxy is required");
  const target = toBigInt(timestamp, "timestamp");
  const window = BigInt(maxAge ?? feed.heartbeat ?? 0);
  const latest = await readLatestRound(rpc, proxy);
  if (!latest) return { round: null, reason: "no-latest", steps: 0 };
  const { phase, aggregatorRound } = splitRoundId(latest.roundId);
  let round = latest;
  let id = aggregatorRound;
  let later = null; // the nearest valid round after the candidate, for plausibility
  for (let steps = 0; steps <= maxSteps; steps += 1) {
    if (isValidRound(round)) {
      if (round.updatedAt <= target) {
        if (window > 0n && target - round.updatedAt > window) {
          return { round: null, reason: "stale-at-event-time", steps, candidate_updated_at: Number(round.updatedAt) };
        }
        if (later && !plausible(round.answer, later.answer, maxJump)) {
          return { round: null, reason: "implausible-jump", steps, candidate_answer: round.answer.toString(), neighbour_answer: later.answer.toString() };
        }
        return { round: { ...round, phase, aggregatorRound: id }, reason: "ok", steps };
      }
      later = round;
    }
    if (id <= 1n) return { round: null, reason: "before-first-round", steps };
    id -= 1n;
    const key = `${proxy}:${phase}:${id}`;
    round = cache?.get(key) ?? null;
    if (!round) {
      round = await readRound(rpc, proxy, joinRoundId(phase, id));
      if (round && cache) cache.set(key, round);
    }
    if (!round) return { round: null, reason: "read-failed", steps };
  }
  return { round: null, reason: "step-limit", steps: maxSteps };
}

function plausible(a, b, maxJump) {
  if (a <= 0n || b <= 0n) return false;
  const jump = BigInt(Math.max(2, Math.floor(maxJump)));
  return a <= b * jump && b <= a * jump;
}

export function staleness(round, feed, now = Math.floor(Date.now() / 1000)) {
  const age = Number(BigInt(now) - round.updatedAt);
  const heartbeat = Number(feed?.heartbeat) || null;
  return { age_seconds: age, heartbeat, stale: heartbeat === null ? null : age > heartbeat };
}

// Full provenance for an oracle observation, in the research doc's vocabulary.
export function oracleObservation(round, feed, { now, asOfBlockHash = null, eventTime = false } = {}) {
  if (!isValidRound(round)) return null;
  const scaled = scaleUnits(round.answer, feed.decimals);
  const fresh = staleness(round, feed, now);
  return {
    kind: "oracle",
    usd_text: scaled.text,
    usd_approx: scaled.approx,
    feed: feed.name,
    base: feed.base,
    proxy: feed.proxy,
    decimals: feed.decimals,
    round_id: round.roundId.toString(),
    updated_at: Number(round.updatedAt),
    answered_in_round: round.answeredInRound.toString(),
    as_of_block_hash: asOfBlockHash,
    event_time: eventTime,
    ...fresh,
  };
}

// Contract-level equity identity. Both calls must return a 32-byte word; a
// revert on either means "not a Robinhood tokenized equity".
const inFlight = new Map();

export async function probeEquityToken(rpc, token, cache = null) {
  const key = String(token).toLowerCase();
  if (cache?.has(key)) return cache.get(key);
  // Singleflight: ~90 fills/s for a newly seen token would otherwise fire ~90
  // duplicate probe pairs before the first resolves and fills the cache.
  if (inFlight.has(key)) return inFlight.get(key);
  const pending = probeEquityTokenUncached(rpc, key, cache).finally(() => inFlight.delete(key));
  inFlight.set(key, pending);
  return pending;
}

async function probeEquityTokenUncached(rpc, key, cache) {
  const [multiplierHex, pausedHex] = await Promise.all([
    call(rpc, key, SELECTORS.uiMultiplier),
    call(rpc, key, SELECTORS.oraclePaused),
  ]);
  let result;
  if (!multiplierHex || !pausedHex || multiplierHex.length !== 66 || pausedHex.length !== 66) {
    result = { equity: false, evidence: "uiMultiplier()/oraclePaused() reverted or returned no word" };
  } else {
    const multiplier = scaleUnits(BigInt(multiplierHex), 18);
    result = {
      equity: true,
      ui_multiplier_text: multiplier.text,
      oracle_paused: BigInt(pausedHex) !== 0n,
      evidence: "contract answered uiMultiplier() and oraclePaused()",
    };
  }
  cache?.set(key, result);
  return result;
}

// Join only an authenticated address, using its official symbol, then check
// the interface and pause state. A caller-supplied ticker cannot select a feed.
export async function feedForToken(rpc, registry, token, symbol, cache = null, issuer = null) {
  const identity = authenticatedIssuer(token, issuer);
  const base = String(identity?.symbol ?? symbol ?? "").toUpperCase();
  const feed = registry.byBase.get(base);
  if (!feed) return { feed: null, reason: "no feed for base" };
  const probe = await probeEquityToken(rpc, token, cache);
  if (!probe.equity) return { feed: null, reason: "token is not a Robinhood tokenized equity", probe };
  if (!identity) return { feed: null, reason: "issuer is not authenticated by the official directory", probe };
  if (probe.oracle_paused) return { feed: null, reason: "token reports oraclePaused", probe };
  return { feed, probe, reason: null };
}
