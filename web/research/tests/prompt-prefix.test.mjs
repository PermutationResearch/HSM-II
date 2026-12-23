// The provider caches the prompt prefix (2026-11-11). A group or implicit tool load appends tools, so the tool list must
// sit after the conversation; otherwise the append rewrites the prefix before every message and the answer step pays
// for its whole input. This pins the property, not the wording.
import test from 'node:test';
import assert from 'node:assert/strict';
import { promptFor } from '../models/streaming-models.mjs';

test('a changed tool list sits after the conversation, so the message prefix survives', () => {
  const messages = [{ role: 'user', content: 'price a BTC 95000 call' }];
  const a = promptFor({ messages, tools: [{ function: { name: 'options_payoff' } }] });
  const b = promptFor({ messages, tools: [{ function: { name: 'option_chain' } }] });
  const toolsAt = a.indexOf('"tools"');
  assert.ok(a.indexOf('"messages"') >= 0 && a.indexOf('"messages"') < toolsAt, 'messages are serialized before tools');
  assert.equal(a.slice(0, toolsAt), b.slice(0, toolsAt), 'the differing tool list is after the whole conversation');
});
