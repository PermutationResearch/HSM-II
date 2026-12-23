// Follow-ups read the thread for comprehension and only the latest message for authorization (owner, 2026-11-11).
import test from 'node:test';
import assert from 'node:assert/strict';
import { followUp } from '../research/follow-up.mjs';

test('a short follow-up routes with the last two user messages and asks for the assumed reading first', () => {
  const f = followUp({ question: 'Bearish', priorUser: ['hi', 'what option position would you suggest based on the expiration end of month', 'BTC'] });
  assert.equal(f.routingQuestion, 'what option position would you suggest based on the expiration end of month\nBTC\nBearish');
  assert.match(f.note, /open with one line stating the reading you assumed/);
  // 2026-11-11 live: "and bearish?" got "I can price a put..." instead of the priced put.
  assert.match(f.note, /run the lookups or pricing for it again, never offer to/);
  assert.match(f.note, /only when a wrong reading would save, watch or change something/);
});

test('a turn that stands on its own, or the first turn, is left alone', () => {
  assert.equal(followUp({ question: 'what is BTC funding on Hyperliquid', priorUser: ['hi'] }), null, 'four words or more stand alone');
  assert.equal(followUp({ question: 'BTC', priorUser: [] }), null, 'nothing to follow');
});
