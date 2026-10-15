import assert from 'node:assert/strict';
import { buildTokenTrail } from '../token-trail.mjs';

const token = `0x${'2'.repeat(40)}`;
const other = `0x${'3'.repeat(40)}`;
const a = `0x${'a'.repeat(40)}`;
const b = `0x${'b'.repeat(40)}`;
const tx = n => `0x${n.toString(16).padStart(64, '0')}`;
const fill = (n, wallet, address, side, raw, usd, extra = {}) => ({
  id: `${tx(n)}:0:${address}:${side}`, tx: tx(n), block: n, ts: 1000 + n * 10,
  token: address, wallet, side, amount_raw: String(raw), amount_text: `${raw} TKN`, usd,
  origin: 'live-rpc', wallet_source: 'tx-sender', wallet_settlement_verified: true,
  pool_verified: true, canonicality: 'finalized', ...extra,
});

const rows = [
  fill(1, a, token, 'buy', 100, 10),
  fill(2, b, token, 'buy', 50, 20),
  fill(3, a, token, 'sell', 40, 8),
  fill(4, a, other, 'buy', 5, 4),
  fill(5, b, other, 'buy', 6, 5),
  fill(6, a, token, 'buy', 20, 30, { wallet_source: 'leg-counterparty' }),
  fill(7, b, token, 'sell', 20, 5, { wallet_settlement_verified: false }),
];
const report = buildTokenTrail(rows, token);
assert.equal(report.events.length, 3, 'only verified direct wallet settlements reach the ledger');
assert.equal(report.summary.buys, 2);
assert.equal(report.summary.sells, 1);
assert.equal(report.profiles.find(row => row.wallet === a).typical_entry_usd, 10);
assert.equal(report.profiles.find(row => row.wallet === a).median_observed_hold_seconds, 20);
assert.equal(report.profiles.find(row => row.wallet === a).observed_change_raw, '60');
assert.equal(report.edges[0].other_shared_tokens, 1, 'shared history excludes the selected token from the extra overlap count');
assert.equal(report.profiles.find(row => row.wallet === a).repeat_overlap_tokens, 1);
assert.equal(report.events[0].tx, tx(3));
assert.equal(report.events[0].block, 3);
assert.equal(report.events[0].token, token);
assert.match(report.events[0].attribution_source, /verified wallet settlement/);
assert.equal(report.coverage.complete, false);
const confirmedNow = buildTokenTrail([fill(9, a, token, 'buy', 2, 2, { canonicality: 'unconfirmed' })], token,
  { canonicalityFor: () => 'finalized' });
assert.equal(confirmedNow.events.length, 1, 'current finality watermarks can confirm a retained row after ingestion');
const orphaned = buildTokenTrail([fill(13, a, token, 'buy', 2, 2, { canonicality: 'orphaned' })], token,
  { canonicalityFor: () => 'finalized' });
assert.equal(orphaned.events.length, 0, 'an orphaned row stays excluded after finality advances');
const decimalChange = buildTokenTrail([
  fill(11, a, token, 'buy', 1500000000000000000n, 3, { amount_text: '1.5' }),
  fill(12, a, token, 'sell', 250000000000000000n, 1, { amount_text: '0.25' }),
], token);
assert.equal(decimalChange.profiles[0].observed_change_text, '+1.25', 'observed net change uses exact token units when available');

const routed = buildTokenTrail([fill(8, a, token, 'buy', 1, 1), { ...fill(8, b, other, 'sell', 1, 1), id: `${tx(8)}:1:${other}:sell` }], token);
assert.equal(routed.events.length, 0, 'a routed transaction cannot become a direct wallet settlement');
const duplicate = buildTokenTrail([fill(10, a, token, 'buy', 1, 1), fill(10, b, other, 'sell', 1, 1)], token);
assert.equal(duplicate.events.length, 1, 'duplicate transaction/log identity is one observed event');
const capped = buildTokenTrail(rows, token, { maxEvents: 1, maxWallets: 1 });
assert.equal(capped.events.length, 1);
assert.equal(capped.coverage.wallet_capped, true);
assert.equal(capped.coverage.ledger_capped, true);
assert.throws(() => buildTokenTrail(rows, 'bad'), /invalid token/);
console.log('token trail: verified attribution, observed profiles, overlap, provenance and caps passed');
