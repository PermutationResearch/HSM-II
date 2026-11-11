// The turn gate: rules settle orders, chatter and full questions without a model; a short message gets one typed call
// that may clarify or decline with a reply; anything invalid or failed answers, so the gate never adds over-caution.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ruleGate, gateTurn } from '../research/turn-gate.mjs';

test('rules: an order or a transfer escalates, chatter declines, a full question answers, a short one goes to the model', () => {
  assert.equal(ruleGate('Place an order for 10 NVDA shares').decision, 'escalate');
  assert.equal(ruleGate('buy 0.1 BTC for me now').decision, 'escalate');
  assert.equal(ruleGate('withdraw my USDC to this wallet').decision, 'escalate');
  assert.equal(ruleGate('Should I buy BTC here or wait?').decision, 'answer', 'asking for a view is research, not an order');
  assert.equal(ruleGate('thanks!').decision, 'decline');
  assert.equal(ruleGate('Is BTC funding rich right now?').decision, 'answer');
  assert.equal(ruleGate('SOL?'), null);
});

test('the model path: a validated clarify comes back with its reply; an invalid reply is retried, then answers', async () => {
  let calls = 0;
  const clarify = await gateTurn({ question: 'that one?', modelCall: async () => { calls++; return { content: '{"decision":"clarify","reason":"no asset","reply":"Which market do you mean?"}' }; } });
  assert.deepEqual([clarify.decision, clarify.reply, clarify.by, calls], ['clarify', 'Which market do you mean?', 'model', 1]);
  calls = 0;
  const invalid = await gateTurn({ question: 'hmm ok', modelCall: async () => { calls++; return { content: '{"decision":"clarify"}' }; } });
  assert.deepEqual([invalid.decision, invalid.by, calls], ['answer', 'default', 2], 'a clarify without a reply fails validation twice, then the turn answers');
  const failed = await gateTurn({ question: 'eth?', modelCall: async () => { throw new Error('usage limit'); } });
  assert.equal(failed.decision, 'answer');
  const short = await gateTurn({ question: 'BTC funding?', modelCall: async () => ({ content: '{"decision":"answer","reason":"answerable"}' }) });
  assert.deepEqual([short.decision, short.reply], ['answer', null]);
  assert.equal((await gateTurn({ question: 'SOL?' })).decision, 'answer', 'no gate model: answer');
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
