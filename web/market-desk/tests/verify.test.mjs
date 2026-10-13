import { officialEntries } from './official-fixture.mjs';
import assert from "node:assert/strict";
import { composeVerdict } from "../verify.mjs";

const REAL = "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619", FAKE = "0xade76ad1f5249e7d90a04837568ebf386f0ac201";
const ibmMeta = { resolved: true, symbol: "IBM", name: "IBM • Robinhood Token", decimals: 18 };
const fakeMeta = { resolved: true, symbol: "IBM", name: "I BUY MEMES", decimals: 18 };
const collision = (dominant) => ({ key: "ibm", peers: 1, dominant, tag: "9619", issuerInGroup: true });

// Official issuer testimony authenticates the exact address, independently of oracle coverage.
const real = composeVerdict({ token: REAL, issuer: officialEntries([{address: REAL, symbol: 'IBM'}])[0], metadata: ibmMeta, equity: { equity: true, ui_multiplier_text: "1", oracle_paused: false }, feed: null, collision: collision(true), mark: 234.1, seen: true, canonicality: "safe" });
assert.equal(real.verdict, "verified-equity");
assert.equal(real.identity.kind, "robinhood-equity");
assert.ok(real.identity.evidence.some((e) => /uiMultiplier\(\)=1/.test(e)));
assert.equal(real.ticker.shared_by, 2);
assert.equal(real.canonicality_of_last_trade, "safe");

// The squatter: same ticker, fails the contract probe, shares the ticker with a verified issuer -> risk, not merely "unverified".
const fake = composeVerdict({ token: FAKE, metadata: fakeMeta, equity: { equity: false }, collision: collision(false), mark: 0.02, seen: true });
assert.equal(fake.verdict, "impersonation-risk");
assert.ok(fake.identity.evidence.some((e) => /reverted/.test(e)));
assert.ok(fake.identity.evidence.some((e) => /IS a verified issuer/.test(e)));

// A memecoin with a unique ticker is simply unverified -- never "fake".
const meme = composeVerdict({ token: "0x" + "c".repeat(40), metadata: { resolved: true, symbol: "CHUMP", name: "Chump", decimals: 18 }, equity: { equity: false }, seen: true });
assert.equal(meme.verdict, "unverified");
assert.equal(meme.ticker.shared_by, 1);

// Allowlisted stablecoin, with a metadata mismatch surfaced rather than hidden.
const usdg = composeVerdict({ token: "0x" + "d".repeat(40), metadata: { resolved: true, symbol: "USDG", decimals: 6 }, anchor: { symbol: "USDG", metadata_matches: true } });
assert.equal(usdg.verdict, "verified-stablecoin");
const shady = composeVerdict({ token: "0x" + "d".repeat(40), metadata: { resolved: true, symbol: "FAKE", decimals: 18 }, anchor: { symbol: "USDG", metadata_matches: false } });
assert.equal(shady.verdict, "verified-stablecoin", "allowlist identity wins");
assert.ok(shady.identity.evidence.some((e) => /WARNING/.test(e)), "but the mismatch must be visible");

// A ticker collision WITHOUT any verified contract in the group is not impersonation risk (nine RUFUS memecoins).
const rufus = composeVerdict({ token: "0x" + "e".repeat(40), metadata: { resolved: true, symbol: "RUFUS", decimals: 18 }, equity: { equity: false }, collision: { key: "rufus", peers: 8, dominant: false, tag: "1e18", issuerInGroup: false } });
assert.equal(rufus.verdict, "unverified");
assert.equal(rufus.ticker.shared_by, 9);

// Oracle divergence is computed when both sides exist.
const nvda = composeVerdict({ token: REAL, issuer: officialEntries([{address: REAL, symbol: 'IBM'}])[0], metadata: ibmMeta, equity: { equity: true, ui_multiplier_text: "1", oracle_paused: false }, feed: { name: "f", proxy: "0xp" }, mark: 233.66, oracle: { available: true, usd_approx: 230.24 } });
assert.ok(Math.abs(nvda.price.execution_vs_oracle_pct - 1.485) < 0.01);

// Never-seen token: no canonicality claim, no mark, but identity still composes.
const unseen = composeVerdict({ token: REAL, issuer: officialEntries([{address: REAL, symbol: 'IBM'}])[0], metadata: ibmMeta, equity: { equity: true, ui_multiplier_text: "1", oracle_paused: false } });
assert.equal(unseen.seen_trading, false); assert.equal(unseen.canonicality_of_last_trade, null); assert.equal(unseen.price.mark_usd, null);

console.log("verify: verified-equity without a feed, impersonation-risk only beside a verified issuer, unverified memecoins, allowlist with visible mismatch, oracle divergence passed");

// Contract: the top-level key set of a verdict is frozen. Adding a field is a
// deliberate schema bump, not a drift.
const CONTRACT = ["token","symbol","name","decimals","verdict","identity","ticker","price","canonicality_of_last_trade","seen_trading","trust_note"].sort();
assert.deepEqual(Object.keys(composeVerdict({ token: REAL })).sort(), CONTRACT, "verify/v1 composer keys drifted");
console.log("verify: v1 key set frozen");
