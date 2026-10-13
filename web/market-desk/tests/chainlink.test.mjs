import { officialEntries } from './official-fixture.mjs';
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import {
  SELECTORS, loadFeedRegistry, splitRoundId, joinRoundId, decodeRound, isValidRound,
  findRoundAt, staleness, oracleObservation, probeEquityToken, feedForToken,
} from "../chainlink.mjs";

const word = (n) => BigInt(n).toString(16).padStart(64, "0");
const roundHex = ({ roundId, answer, startedAt, updatedAt, answeredInRound = roundId }) =>
  "0x" + [roundId, answer, startedAt, updatedAt, answeredInRound].map(word).join("");

// --- registry keyed by address, joined by base ---
const registry = loadFeedRegistry(JSON.parse(await readFile(new URL("../data/chainlink-feeds.json", import.meta.url), "utf8")));
assert.ok(registry.size >= 30, `expected the staged registry, got ${registry.size} feeds`);
const googl = registry.byBase.get("GOOGL");
assert.equal(googl.proxy, "0xf6f373a037c30f0e5010d854385ca89185ae638b", "feed identity is the proxy address");
assert.equal(googl.decimals, 8);
assert.equal(googl.heartbeat, 86400);
assert.equal(registry.byBase.get("IBM"), undefined, "no IBM feed exists on this chain; the registry must not invent one");

// --- proxy round ids: (phase << 64) | aggregatorRound ---
const latestId = 18446744073709552314n; // observed live: phase 1, aggregator round 698
assert.deepEqual(splitRoundId(latestId), { phase: 1n, aggregatorRound: 698n });
assert.equal(joinRoundId(1n, 698n), latestId);

// --- validation: zeros and junk are not prices ---
assert.equal(isValidRound(decodeRound(roundHex({ roundId: joinRoundId(1, 0), answer: 0, startedAt: 0, updatedAt: 0 }))), false, "round 0 (zeros) is invalid");
assert.equal(isValidRound(decodeRound(roundHex({ roundId: 5n, answer: 100, startedAt: 1, updatedAt: 1, answeredInRound: 4n }))), false, "an answer carried from an earlier round is stale");
assert.equal(decodeRound("0x"), null, "empty payload decodes to null");

// --- event-time lookup with a fake feed: walk back, skip junk, stop at round 1 ---
const PHASE = 1n;
const series = { // aggregatorRound -> [answer (8 dp), updatedAt]
  1n: [36291999999_00000000n, 1_750_550_400n],   // junk first round of the phase (observed live: $36B)
  2n: [300_00000000n, 1_756_900_000n],
  3n: [310_00000000n, 1_756_930_000n],
  4n: [338_27500000n, 1_756_990_000n],           // latest
};
const proxy = googl.proxy;
const fakeRpc = async (method, [{ to, data }]) => {
  assert.equal(method, "eth_call");
  assert.equal(to, proxy);
  let id;
  if (data === SELECTORS.latestRoundData) id = 4n;
  else if (data.startsWith(SELECTORS.getRoundData)) id = splitRoundId(BigInt("0x" + data.slice(10))).aggregatorRound;
  else throw new Error("execution reverted");
  const entry = series[id];
  if (!entry) return roundHex({ roundId: joinRoundId(PHASE, id), answer: 0, startedAt: 0, updatedAt: 0 });
  return roundHex({ roundId: joinRoundId(PHASE, id), answer: entry[0], startedAt: entry[1], updatedAt: entry[1] });
};

const at = await findRoundAt(fakeRpc, googl, 1_756_950_000n, { cache: new Map() });
assert.equal(at.reason, "ok");
assert.equal(at.round.aggregatorRound, 3n, "must pick the round at or immediately before the event time, not latest");
assert.equal(at.round.answer, 310_00000000n);

// An event before every plausible round: the walk reaches junk round 1, which is
// 73 days older than the event -- far outside the 24h heartbeat. Must be null
// WITH a reason, never the $36B price.
const before = await findRoundAt(fakeRpc, googl, 1_756_000_000n);
assert.equal(before.round, null, "never the junk round-1 price");
assert.equal(before.reason, "stale-at-event-time");
assert.equal(before.candidate_updated_at, 1_750_550_400);

// The same junk round INSIDE the heartbeat window (an event on launch day) is
// caught by the plausibility gate instead: $36B vs the $300 neighbour.
const launchDay = await findRoundAt(fakeRpc, googl, 1_750_560_000n, { maxAge: 10 ** 9 });
assert.equal(launchDay.round, null, "a 120,000,000x jump is not a price");
assert.equal(launchDay.reason, "implausible-jump");

const latest = await findRoundAt(fakeRpc, googl, 1_800_000_000n, { maxAge: 10 ** 9 });
assert.equal(latest.round.aggregatorRound, 4n);
const latestStale = await findRoundAt(fakeRpc, googl, 1_800_000_000n);
assert.equal(latestStale.reason, "stale-at-event-time", "even the latest round is unusable for an event far past its heartbeat");

// --- bounded walk: maxSteps stops a runaway ---
let calls = 0;
const endless = async () => { calls += 1; return roundHex({ roundId: joinRoundId(PHASE, 500n), answer: 1, startedAt: 9e9, updatedAt: 9e9 }); };
const capped = await findRoundAt(endless, googl, 1n, { maxSteps: 5 });
assert.equal(capped.round, null); assert.equal(capped.reason, "step-limit");
assert.ok(calls <= 7, `walk-back must be bounded, made ${calls} calls`);
assert.deepEqual(await findRoundAt(async () => { throw new Error("revert"); }, googl, 1n), { round: null, reason: "no-latest", steps: 0 });
await assert.rejects(findRoundAt(fakeRpc, { heartbeat: 1 }, 1n), /feed.proxy/);

// --- staleness against the feed heartbeat ---
const fresh = decodeRound(roundHex({ roundId: 9n, answer: 1, startedAt: 1000, updatedAt: 1000 }));
assert.equal(staleness(fresh, googl, 1000 + 86399).stale, false);
assert.equal(staleness(fresh, googl, 1000 + 86401).stale, true, "older than the heartbeat is stale");
assert.equal(staleness(fresh, { heartbeat: null }, 5000).stale, null, "no heartbeat -> unknown, not 'fresh'");

// --- provenance record ---
const obs = oracleObservation(at.round, googl, { now: 1_756_951_000, asOfBlockHash: "0xabc", eventTime: true });
assert.equal(obs.kind, "oracle");
assert.equal(obs.usd_text, "310", "8-decimal answer scaled exactly");
assert.equal(obs.round_id, joinRoundId(PHASE, 3n).toString());
assert.equal(obs.proxy, proxy);
assert.equal(obs.event_time, true);
assert.equal(oracleObservation(decodeRound(roundHex({ roundId: 1n, answer: 0, startedAt: 0, updatedAt: 0 })), googl), null, "invalid rounds never become observations");

// --- identity: the two-factor gate (acceptance test: anchor impersonation) ---
const REAL = "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619", FAKE = "0xade76ad1f5249e7d90a04837568ebf386f0ac201";
const identityRpc = async (method, [{ to, data }]) => {
  if (to === REAL && data === SELECTORS.uiMultiplier) return "0x" + word(10n ** 18n);
  if (to === REAL && data === SELECTORS.oraclePaused) return "0x" + word(0);
  throw new Error("execution reverted");
};
const real = await probeEquityToken(identityRpc, REAL);
assert.equal(real.equity, true); assert.equal(real.ui_multiplier_text, "1"); assert.equal(real.oracle_paused, false);
assert.equal((await probeEquityToken(identityRpc, FAKE)).equity, false, "a squatter must fail the contract probe");

// A squatter whose symbol matches a real feed must NOT be joined to it.
const gmeRegistry = loadFeedRegistry([{ base: "GME", proxy: "0x27c71df6a64fb476468edf256cf72c038bab5b67", decimals: 8, heartbeat: 86400 }]);
const joined = await feedForToken(identityRpc, gmeRegistry, FAKE, "GME");
assert.equal(joined.feed, null, "symbol match alone must never attach an oracle feed");
assert.match(joined.reason, /not a Robinhood tokenized equity/);
const realJoin = await feedForToken(identityRpc, gmeRegistry, REAL, "GME", null, officialEntries([{address:REAL,symbol:"GME"}])[0]);
assert.equal(realJoin.feed?.proxy, "0x27c71df6a64fb476468edf256cf72c038bab5b67", "a proven equity token joins its feed");

console.log("chainlink: registry-by-address, phase-aware round walk-back skipping junk rounds, staleness, provenance, and the official issuer and interface gate passed");

const copycatJoin = await feedForToken(identityRpc, gmeRegistry, REAL, "GME");
assert.equal(copycatJoin.feed, null, 'even a working equity interface cannot join an oracle without official issuer testimony');
