// The playbook State block is working memory (live, 2026-11-13: the funding answer ended with it unasked); it leaves
// the answer unless the person asked to show or save state.
import test from 'node:test';
import assert from 'node:assert/strict';
import { stripStateBlock } from '../research/answer-cleanup.mjs';

const answer = 'The premium persists on the weekly means.\n\n**What would invalidate the stance:** a higher Bybit mean.\n\n**State**\n- coin: BTC\n- venues read: hyperliquid, bybit\n- step: both data steps complete';
test('an unasked State block is removed, everything before it stays', () => {
  assert.equal(stripStateBlock(answer, 'Do the Hyperliquid premium and the Bybit lag persist?'), 'The premium persists on the weekly means.\n\n**What would invalidate the stance:** a higher Bybit mean.');
  assert.equal(stripStateBlock('Answer.\n\n```state\ncoin: BTC\n```\n\nMore.', 'q'), 'Answer.\n\nMore.');
  assert.equal(stripStateBlock('## State\n- a: 1\n## Next\nKept.', 'q'), '## Next\nKept.', 'only the State section goes');
});
test('asked for, it stays', () => {
  assert.equal(stripStateBlock(answer, 'show state'), answer);
  assert.equal(stripStateBlock(answer, 'save state please'), answer);
});
