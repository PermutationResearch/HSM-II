import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { runAgentTurn } from '../../research/core/local-research-agent.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { thalexTools } from '../research/thalex-options.mjs';
import { market, NOW, EXPIRY } from './thalex-fixture.mjs';

const payoff = () => thalexTools(market(), { now: () => NOW }).find(t => t.name === 'options_payoff');
const near = (actual, expected, label) => assert.ok(Math.abs(actual - expected) <= 0.02, `${label}: ${actual} versus ${expected}`);

test('long and short puts have finite contractual limits at zero underlying, including quantity', async () => {
  for (const side of ['long', 'short']) {
    const result = await payoff().handler({ legs: [{ type: 'put', side, strike: 100000, expiry: EXPIRY, quantity: 2 }] });
    assert.equal(result.profit_unbounded, false, `${side} put has finite maximum profit`);
    assert.equal(result.loss_unbounded, false, `${side} put has finite maximum loss`);
    near(result.max_profit, side === 'long' ? 200000 - result.net_premium : -result.net_premium, `${side} put profit`);
    near(result.max_loss, side === 'long' ? -result.net_premium : -200000 - result.net_premium, `${side} put loss`);
    assert.equal(result.risk_limits_basis, 'contractual_at_expiry');
  }
});

test('call tails report an absent finite bound rather than the edge of the chart', async () => {
  const long = await payoff().handler({ legs: [{ type: 'call', strike: 100000, expiry: EXPIRY }] });
  assert.equal(long.profit_unbounded, true);
  assert.equal(long.max_profit, null);
  near(long.max_loss, -long.net_premium, 'long call loss');
  const short = await payoff().handler({ legs: [{ type: 'call', side: 'short', strike: 100000, expiry: EXPIRY }] });
  assert.equal(short.loss_unbounded, true);
  assert.equal(short.max_loss, null);
  near(short.max_profit, -short.net_premium, 'short call profit');
});

test('contractual limits and break-evens include strikes beyond the plotted range', async () => {
  const feed = market(), snapshot = feed.optionsSnapshot;
  feed.optionsSnapshot = async (...args) => Object.fromEntries(Object.entries(await snapshot(...args)).map(([id, row]) => [id, { ...row, iv: 0.01 }]));
  const tool = thalexTools(feed, { now: () => NOW }).find(t => t.name === 'options_payoff');
  const result = await tool.handler({ legs: [{ type: 'put', strike: 90000, expiry: EXPIRY }, { type: 'put', side: 'short', strike: 80000, expiry: EXPIRY }] });
  assert.ok(result.range[0] > 90000, 'both spread strikes sit below the displayed range');
  assert.equal(result.profit_unbounded, false);
  assert.equal(result.loss_unbounded, false);
  near(result.max_profit, 10000 - result.net_premium, 'put spread profit');
  near(result.max_loss, -result.net_premium, 'put spread loss');
  assert.equal(result.breakevens.length, 1);
  near(result.breakevens[0], 90000 - result.net_premium, 'break-even outside chart');
});

test('strategy quantity scales both legs and preserves mark-based USD provenance', async () => {
  const tool = payoff();
  assert.ok(tool.inputSchema.properties.quantity, 'shorthand exposes quantity to the agent');
  const one = await tool.handler({ strategy: 'straddle', expiry: EXPIRY });
  const two = await tool.handler({ strategy: 'straddle', expiry: EXPIRY, quantity: 2 });
  assert.deepEqual(two.legs.map(leg => leg.quantity), [2, 2]);
  near(two.net_premium, 2 * one.net_premium, 'premium scales with quantity');
  near(two.greeks.delta, 2 * one.greeks.delta, 'delta scales with quantity');
  assert.deepEqual(two.units, { premium: 'USD', pnl: 'USD', strike: 'USD', quantity: 'BTC' });
  assert.equal(two.source, 'Thalex public market data');
  assert.equal(two.quote_kind, 'mark');
  assert.equal(two.observed_at, NOW / 1000);
  assert.match(two.note, /not an executable quote/i);
  assert.match(two.note, /fees.*excluded/i);
});

// The provider is scripted here: this checks the real agent/tool/storage boundary,
// while model interpretation of the question belongs to the routing evaluation.
test('an options question executes its requested position and exposes retained evidence through the agent', async () => {
  const home = mkdtempSync(join(tmpdir(), 'research-options-turn-'));
  let evidence = createEvidenceStore({ home }), step = 0;
  const events = [], args = { underlying: 'BTC', exchange: 'thalex', strategy: 'put', expiry: EXPIRY, strike: 100000, quantity: 2 };
  try {
    const answer = await runAgentTurn({
      question: `Price a long BTC put at strike 100000 for ${EXPIRY}, quantity 2, using Thalex marks. Show the premium and payoff; do not place an order.`,
      tools: [payoff()], evidenceStore: evidence, threadId: 'options-acceptance', emit: event => events.push(event),
      modelCall: async ({ messages }) => {
        if (!step++) return { tool_calls: [{ function: { name: 'options_payoff', arguments: args } }] };
        const result = messages.filter(message => message.role === 'tool').map(message => JSON.parse(message.content)).find(value => value.kind === 'options_payoff');
        assert.ok(result, 'the model receives the actual options result');
        assert.match(result.interactive_controls, /Edit strategy/);
        assert.equal(result.risk_limits_basis, 'contractual_at_expiry');
        return { content: 'The mark-based position and its contractual payoff are displayed. Fees and slippage are excluded.' };
      },
    });
    assert.match(answer, /mark-based position/);
    const card = events.find(event => event.type === 'evidence' && event.name === 'options_payoff');
    const reference = events.find(event => event.type === 'evidence_ref' && event.name === 'options_payoff');
    assert.ok(card, 'the real handler result reaches the options renderer');
    assert.ok(reference?.evidence_id, 'the displayed position has retained evidence');
    assert.equal(card.data.legs[0].quantity, 2);
    assert.equal(card.data.profit_unbounded, false);
    const retained = evidence.get(reference.evidence_id);
    assert.deepEqual(retained.args, args);
    assert.equal(retained.payload.net_premium, card.data.net_premium);
    assert.equal(retained.payload.source, 'Thalex public market data');
    evidence.close();
    evidence = createEvidenceStore({ home });
    assert.deepEqual(evidence.get(reference.evidence_id).payload, card.data, 'closing and reopening SQLite preserves the exact position result');
  } finally {
    evidence.close();
    rmSync(home, { recursive: true, force: true });
  }
});
