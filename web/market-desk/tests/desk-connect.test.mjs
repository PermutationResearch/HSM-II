import assert from 'node:assert/strict';
import { secp256k1 } from '@noble/curves/secp256k1.js';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil } from '../harness-council.mjs';
import { personalSignHash, addressOfPublicKey } from '../eth-signature.mjs';
import { createConnections, approvalsOn, classifyPlaced, mapOrderArgs, agentAccount, positionsSummary, LEVEL_TOOLS, NEVER_TOOLS, PREVIEW_TTL_S } from '../desk-connect.mjs';
import { TOOLS } from './fake-robinhood.mjs';

const T0 = 1_800_000_000;
const SCHEMA = TOOLS.find(t => t.name === 'place_equity_order').inputSchema;

// Pure parsers fail closed.
{
  assert.equal(approvalsOn({ trade_approvals_enabled: true }), true);
  assert.equal(approvalsOn({ settings: { trade_approvals: 'off' } }), false);
  assert.equal(approvalsOn({ enabled: true }), null, 'a flag not about approvals says nothing');
  assert.equal(approvalsOn({ trade_approvals_enabled: true, legacy_approvals: false }), null, 'contradictory replies are unreadable');
  assert.equal(classifyPlaced({ order: { state: 'pending_approval' } }), 'pending_approval');
  assert.equal(classifyPlaced({ order: { state: 'filled' } }), 'not_pending');
  assert.equal(classifyPlaced({ order: { state: 'pending_approval' }, instrument: { status: 'active' } }), 'not_pending', 'any other state is not trusted');
  assert.equal(classifyPlaced({ ok: true }), 'unknown');
  assert.equal(agentAccount({ results: [{ account_number: 'A', type: 'individual' }, { account_number: 'B', nickname: 'MCP account' }] }), 'B');
  assert.equal(agentAccount({ results: [{ account_number: 'A', nickname: 'agent 1' }, { account_number: 'B', nickname: 'MCP' }] }), null, 'ambiguous means none');
  assert.deepEqual(positionsSummary({ results: [{ symbol: 'NVDA', quantity: '3', market_value: '540', account_number: 'ACC-MAIN' }] }),
    [{ symbol: 'NVDA', quantity: 3, market_value: 540 }], 'no account numbers reach agent context');
}

// Order mapping fills the live schema exactly, picks a plain limit day order, and refuses fields it cannot fill.
{
  const { args } = mapOrderArgs(SCHEMA, { symbol: 'NVDA', side: 'buy', quantity: 2, limitPrice: 150, account: 'ACC-MCP' });
  assert.deepEqual(args, { symbol: 'NVDA', side: 'buy', quantity: 2, limit_price: 150, type: 'limit', time_in_force: 'gfd', account_number: 'ACC-MCP' });
  assert.match(mapOrderArgs(SCHEMA, { symbol: 'NVDA', side: 'buy', quantity: 2, limitPrice: 150, account: null }).error, /MCP account could not be identified/);
  const extra = { ...SCHEMA, required: [...SCHEMA.required, 'dollar_amount'], properties: { ...SCHEMA.properties, dollar_amount: { type: 'number' } } };
  assert.match(mapOrderArgs(extra, { symbol: 'NVDA', side: 'buy', quantity: 2, limitPrice: 150, account: 'X' }).error, /does not fill: dollar_amount/);
  const stopOnly = { ...SCHEMA, properties: { ...SCHEMA.properties, type: { enum: ['market', 'stop_limit'] } } };
  assert.match(mapOrderArgs(stopOnly, { symbol: 'NVDA', side: 'buy', quantity: 2, limitPrice: 150, account: 'X' }).error, /no plain limit order/);
}

// A stub broker: records every call and answers like Robinhood.
function world({ approvals = true, placeState = 'pending_approval' } = {}) {
  const store = openHarnessStore(':memory:');
  let clock = T0;
  const calls = [];
  const knobs = { approvals, placeState };
  const broker = {
    async listTools() { return TOOLS; },
    async call(name, args) {
      calls.push({ name, args });
      return {
        get_equity_positions: { results: [{ symbol: 'NVDA', quantity: '3', market_value: '540', account_number: 'ACC-MAIN' }] },
        get_trade_approval_setting: { trade_approvals_enabled: knobs.approvals },
        get_accounts: { results: [{ account_number: 'ACC-MAIN' }, { account_number: 'ACC-MCP', nickname: 'MCP account' }] },
        review_equity_order: { review: { ok: true } },
        place_equity_order: { order: { id: 'ord-1', state: knobs.placeState } },
      }[name] ?? {};
    },
  };
  const c = createConnections(store, { broker, now: () => clock });
  const council = createCouncil(store, { eligibility: { jurisdiction: 'CA', status: 'confirmed' } });
  const call = council.propose({ at: T0, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 't', falsifier: 'f',
    facts: { quote_fresh: true, pool_health: 'ok', edge_bps: 30, signal_status: 'forward-testing', evidence: [] } });
  council.accept(call.id, { pre_mortem: 'gap down', acked: call.checklist.map(i => i.id), entry_price: 150, at: T0 });
  return { store, c, calls, knobs, council, call: () => council.get(call.id), tick: s => { clock += s; } };
}

// Levels: up needs a verified connection; Level 3 needs approvals ON read in the last 10 minutes; down is always free.
{
  const w = world({ approvals: false });
  assert.throws(() => w.c.setLevel(1), /connect and verify Robinhood first/);
  const v = await w.c.verify();
  assert.equal(v.positions, 1);
  assert.equal(v.approvals_on, false);
  w.c.setLevel(2);
  assert.throws(() => w.c.setLevel(3), /turn trade approvals ON/);
  w.knobs.approvals = true;
  await w.c.approvalsCheck();
  w.tick(601);
  assert.throws(() => w.c.setLevel(3), /turn trade approvals ON/, 'a stale ON reading is not enough');
  await w.c.approvalsCheck();
  assert.equal(w.c.setLevel(3).level, 3);
  assert.equal(w.c.setLevel(0).level, 0);
}

// Never-tools are refused at every level and leave a receipt; tools above the current level are refused too.
{
  const w = world();
  await w.c.verify();
  w.c.setLevel(1);
  await assert.rejects(w.c.preview({ call: w.call(), quantity: 1, limitPrice: 150 }), /needs level 2/);
  assert.ok(NEVER_TOOLS.every(t => !Object.values(LEVEL_TOOLS).flat().includes(t)), 'no level lists a never-tool');
  assert.ok(!w.calls.some(x => x.name === 'review_equity_order'), 'nothing reached Robinhood');
  assert.ok(w.c.receipts().length >= 2, 'verify calls are recorded');
}

// Below level 1 the positions read is refused by the call guard itself, recorded, and never reaches Robinhood.
{
  const w = world();
  await w.c.verify();
  const before = w.calls.length;
  assert.equal(await w.c.portfolioContext(), null);
  assert.equal(w.calls.length, before, 'Robinhood was not called');
  assert.equal(w.c.receipts()[0].error, 'refused by policy');
  w.c.setLevel(1);
  const ctx = await w.c.portfolioContext();
  assert.deepEqual(ctx.positions, [{ symbol: 'NVDA', quantity: 3, market_value: 540 }]);
  assert.equal(ctx.verified, false, 'portfolio is unverified context, never evidence');
}

// Staging: limits, previewed-exactly, approvals re-read just before placing, single-use, expiring.
{
  const w = world();
  await w.c.verify();
  w.c.setLevel(3);
  await assert.rejects(w.c.preview({ call: w.call(), quantity: 10, limitPrice: 150 }), /over your per-order limit of \$500/);
  const p = await w.c.preview({ call: w.call(), quantity: 2, limitPrice: 150 });
  assert.equal(p.can_stage, true);
  assert.deepEqual(w.calls.find(x => x.name === 'review_equity_order').args.account_number, 'ACC-MCP', 'the MCP account is targeted');
  const r = await w.c.stage(p.preview_id);
  assert.equal(r.status, 'pending_approval');
  const placed = w.calls.filter(x => x.name === 'place_equity_order');
  assert.equal(placed.length, 1);
  assert.deepEqual(placed[0].args, { symbol: 'NVDA', side: 'buy', quantity: 2, limit_price: 150, type: 'limit', time_in_force: 'gfd', account_number: 'ACC-MCP' });
  const order = w.calls.findIndex(x => x.name === 'place_equity_order');
  assert.equal(w.calls[order - 1].name, 'get_trade_approval_setting', 'approvals are read immediately before placing');
  await assert.rejects(w.c.stage(p.preview_id), /already used/);
  await assert.rejects(w.c.preview({ call: w.call(), quantity: 1, limitPrice: 150 }), /already has an order waiting/);
  assert.equal(w.c.stagings()[0].status, 'pending_approval');
}

// If approvals were turned off after the level was set, nothing is sent and the level drops to 2.
{
  const w = world();
  await w.c.verify();
  w.c.setLevel(3);
  const p = await w.c.preview({ call: w.call(), quantity: 1, limitPrice: 150 });
  w.knobs.approvals = false;
  await assert.rejects(w.c.stage(p.preview_id), /not ON, so nothing was sent/);
  assert.equal(w.calls.filter(x => x.name === 'place_equity_order').length, 0);
  assert.equal(w.c.state().level, 2);
}

// A reply that does not read as "awaiting approval" is a breach: alert, record, back to level 2.
{
  const w = world({ placeState: 'filled' });
  await w.c.verify();
  w.c.setLevel(3);
  const p = await w.c.preview({ call: w.call(), quantity: 1, limitPrice: 150 });
  const r = await w.c.stage(p.preview_id);
  assert.equal(r.status, 'not_pending');
  assert.match(r.alert, /did not report this order as waiting for your approval/);
  assert.equal(w.c.state().level, 2);
  assert.equal(w.c.state().breaches.length, 1);
}

// Previews expire, and the daily limit counts every order sent today.
{
  const w = world();
  await w.c.verify();
  w.c.setLevel(3);
  w.c.setLimits({ max_order_usd: 500, max_daily_staged_usd: 600 });
  const p = await w.c.preview({ call: w.call(), quantity: 3, limitPrice: 150 });
  w.tick(PREVIEW_TTL_S + 1);
  await assert.rejects(w.c.stage(p.preview_id), /expired/);
  await w.c.approvalsCheck();
  const p2 = await w.c.preview({ call: w.call(), quantity: 3, limitPrice: 150 });
  await w.c.stage(p2.preview_id);
  const second = w.council.propose({ at: T0, symbol: 'AMD', signal: 'x', side: 'buy', facts: { quote_fresh: true, pool_health: 'ok', edge_bps: 30, signal_status: 'forward-testing', evidence: [] } });
  w.council.accept(second.id, { pre_mortem: 'p', acked: second.checklist.map(i => i.id), entry_price: 100, at: T0 });
  await assert.rejects(w.c.preview({ call: w.council.get(second.id), quantity: 2, limitPrice: 100 }), /daily limit of \$600 \(\$450 staged today\)/);
  assert.throws(() => w.c.setLimits({ max_order_usd: 900, max_daily_staged_usd: 600 }), /cannot exceed the daily limit/);
}

// Only accepted, open calls can be staged.
{
  const w = world();
  await w.c.verify();
  w.c.setLevel(3);
  const open = w.council.propose({ at: T0, symbol: 'AMD', signal: 'x', side: 'buy', facts: { quote_fresh: true, pool_health: 'ok', evidence: [] } });
  await assert.rejects(w.c.preview({ call: w.council.get(open.id), quantity: 1, limitPrice: 10 }), /only an accepted, open call/);
}

// Wallet: watch, then prove control with a single-use, expiring signed message.
{
  const w = world();
  const key = secp256k1.utils.randomSecretKey();
  const address = addressOfPublicKey(secp256k1.getPublicKey(key, false));
  const sign = message => { const s = secp256k1.sign(personalSignHash(message), key, { prehash: false, format: 'recovered' }); return `0x${Buffer.concat([s.subarray(1), Buffer.from([27 + s[0]])]).toString('hex')}`; };
  assert.throws(() => w.c.watchWallet('0x123'), /40 hex characters/);
  w.c.watchWallet(address.toUpperCase().replace('0X', '0x'));
  const { message } = w.c.walletChallenge();
  assert.match(message, /does not approve any transaction/);
  const other = secp256k1.utils.randomSecretKey();
  const wrong = (() => { const s = secp256k1.sign(personalSignHash(message), other, { prehash: false, format: 'recovered' }); return `0x${Buffer.concat([s.subarray(1), Buffer.from([27 + s[0]])]).toString('hex')}`; })();
  assert.throws(() => w.c.verifyWallet(wrong), /not 0x/);
  assert.throws(() => w.c.verifyWallet(sign(message)), /ask for a message to sign first/, 'a challenge is single-use, even after a wrong signature');
  const fresh = w.c.walletChallenge();
  w.tick(601);
  assert.throws(() => w.c.verifyWallet(sign(fresh.message)), /expired/);
  const last = w.c.walletChallenge();
  assert.equal(w.c.verifyWallet(sign(last.message)).level, 'W1');
}
console.log('desk connect tests passed');
