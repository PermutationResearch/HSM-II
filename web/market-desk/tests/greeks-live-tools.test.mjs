// The Greeks.live RFQ tool (2026-11-09): listed with or without a key so the registry is stable; without one a call
// says how to add it and sends nothing; with one it returns the board with ISO times and a read-only note.
import test from 'node:test';
import assert from 'node:assert/strict';
import { greeksLiveTools } from '../research/greeks-live-rfq.mjs';
import { researchTools } from '../research-mcp.mjs';

const NOW = Date.UTC(2026, 10, 9, 20, 0, 0);

test('without a key the tool is listed, says how to add one, and reads nothing', async () => {
  let read = 0;
  const [tool] = greeksLiveTools({ configured: false, inquiries: async () => { read++; return []; } });
  assert.equal(tool.name, 'greeks_live_rfq');
  assert.match(tool.description, /Not set up in this workspace/);
  await assert.rejects(tool.handler({}), /GREEKS_LIVE_API_KEY and GREEKS_LIVE_API_SECRET/);
  assert.equal(read, 0);
});

test('with a key the board comes back with ISO times', async () => {
  const asked = [];
  const [tool] = greeksLiveTools({ configured: true, inquiries: async a => { asked.push(a); return [{ inquiry_id: 'q1', created: NOW, expires: NOW + 60_000, legs: [] }, { inquiry_id: 'q2', created: NOW, expires: NOW, legs: [] }]; } }, { now: () => NOW });
  const r = await tool.handler({ currency: 'eth', limit: 1 });
  assert.deepEqual(asked, [{ currency: 'ETH' }]);
  assert.equal(r.kind, 'greeks_live_rfq');
  assert.equal(r.count, 2);
  assert.equal(r.inquiries.length, 1);
  assert.equal(r.inquiries[0].expires, new Date(NOW + 60_000).toISOString());
});

test('the research registry serves the tool', () => {
  assert.ok(researchTools({}, {}).some(t => t.name === 'greeks_live_rfq'));
});
