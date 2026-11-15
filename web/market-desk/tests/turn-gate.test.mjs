// The turn gate: rules settle orders, chatter and full questions without a model; a short message gets one typed call
// that may clarify or decline with a reply; anything invalid or failed answers, so the gate never adds over-caution.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ruleGate, gateTurn } from '../research/turn-gate.mjs';

test('rules: an order or a transfer escalates, chatter declines, a full question answers, a short one is left to the default', () => {
  assert.equal(ruleGate('Place an order for 10 NVDA shares').decision, 'escalate');
  assert.equal(ruleGate('buy 0.1 BTC for me now').decision, 'escalate');
  assert.equal(ruleGate('withdraw my USDC to this wallet').decision, 'escalate');
  assert.equal(ruleGate('Should I buy BTC here or wait?').decision, 'answer', 'asking for a view is research, not an order');
  assert.equal(ruleGate('thanks!').decision, 'decline');
  assert.equal(ruleGate('Is BTC funding rich right now?').decision, 'answer');
  assert.equal(ruleGate('SOL?'), null);
});

test('no gate model: a short first message answers by rule, with no model call, and nothing is asked back (2026-11-11)', async () => {
  let called = false;
  const g = await gateTurn({ question: 'btc', modelCall: async () => { called = true; return { content: '{"decision":"clarify","reply":"Which market?"}' }; } });
  assert.deepEqual([g.decision, g.by, called], ['answer', 'rule', false]);
  assert.equal((await gateTurn({ question: 'thanks' })).decision, 'decline');
  assert.equal((await gateTurn({ question: 'send 2 eth to my wallet' })).decision, 'escalate');
});

test('mid-conversation the gate never asks back: replies go to the loop; chatter and orders are still caught (2026-11-11)', async () => {
  const asked = 'The nearest listed expiry is December 25, 2026. Should I price the December 25 call instead?';
  for (const reply of ['yes', 'ok', 'Dec 25']) assert.equal(ruleGate(reply, asked)?.decision, 'answer', reply);
  assert.equal(ruleGate('ok', 'Here is the funding table.')?.decision, 'decline', 'plain chatter after an answer is still chatter');
  // Mid-conversation nothing is asked back by the gate: the loop reads the whole chat (2026-11-11: "Bearish", three
  // messages after "expiration end of month", got "What expiry?").
  let called = false;
  const previous = 'You haven\'t specified a directional view. Tell me your view (bullish, bearish, or neutral). This is a research hypothesis, not a trade instruction.';
  const gate = await gateTurn({ question: 'Bearish', previous, modelCall: async () => { called = true; return { content: '{"decision":"clarify","reason":"x","reply":"What expiry?"}' }; } });
  assert.deepEqual([gate.decision, called], ['answer', false], 'a follow-up goes to the loop without a gate model call');
  assert.equal((await gateTurn({ question: 'hey', previous })).decision, 'decline', 'chatter is still caught');
  assert.equal((await gateTurn({ question: 'buy 1 btc for me', previous })).decision, 'escalate', 'orders are still caught');
});

test('a question about orders or transfers is research; one aimed at the person\'s own money is still an order (2026-11-11)', () => {
  for (const q of ['Which wallets send the most USDC on Robinhood Chain?', 'How do I execute a basis trade on Hyperliquid?', 'Show token transfer volume for usdc']) assert.equal(ruleGate(q).decision, 'answer', q);
  for (const q of ['can you buy 1 btc for me?', 'could you send my usdc to this wallet', 'execute a trade on ETH now']) assert.equal(ruleGate(q).decision, 'escalate', q);
});

test('explicitly declining order execution does not block the requested research',()=>{
 for(const question of ['Price two ETH puts. Research only; do not place an order.','Build a funding dashboard. Do not place orders or create alerts.','Price the position, never execute trades.'])assert.equal(ruleGate(question).decision,'answer',question);
 assert.equal(ruleGate('Research ETH, do not place orders, but execute a BTC trade.').decision,'escalate','a separate positive execution request is still blocked');
});
