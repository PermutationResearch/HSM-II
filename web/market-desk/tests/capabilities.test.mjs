// What the desk can do (owner, 2026-11-13): built from the live tool map with plain example questions per area, so the
// answer names the real features (volatility, fundamentals, factor breakdown, Bybit funding, trenches, reports).
import test from 'node:test';
import assert from 'node:assert/strict';
import { createCapabilities, EXAMPLES } from '../research/capabilities.mjs';
import { GROUPS } from '../../research/core/tool-map.mjs';

test('every area with examples comes from the tool map, and the rest are listed under also', () => {
  const r = createCapabilities().handler();
  assert.equal(r.kind, 'desk_capabilities');
  assert.deepEqual(r.areas.map(a => a.id).sort(), Object.keys(EXAMPLES).filter(id => GROUPS.some(g => g.id === id)).sort(), 'no example area missing from the map');
  assert.equal(r.areas.length + r.also.length, GROUPS.length, 'every group appears once');
  const equities = r.areas.find(a => a.id === 'equities');
  assert.match(equities.covers, /13F holders, insiders, dark-pool flow, Toraniko factors/);
  assert.ok(equities.examples.includes('How volatile is NVDA right now?'));
  assert.ok(r.areas.find(a => a.id === 'perps').examples.some(q => /Bybit/.test(q)));
});

// Claude answered "whats this capable of doing ?" from memory twice with the tool offered and named, so the server
// answers such questions with the tool's result in hand. The pattern takes questions about the desk, not about assets.
test('questions about the desk are recognised; questions about assets are not', async () => {
  const { CAPABILITY_QUESTION, capabilityNote } = await import('../research/capabilities.mjs');
  for (const q of ['whats this capable of doing ?', 'what are you capable of', 'what can you do?', 'What can this do for me?', 'how do I use this', 'what should I ask']) assert.ok(CAPABILITY_QUESTION.test(q), q);
  for (const q of ['How volatile is NVDA?', 'Is BTC capable of new highs', 'what can BTC do next week']) assert.ok(!CAPABILITY_QUESTION.test(q), q);
  assert.match(capabilityNote(createCapabilities().handler()), /How volatile is NVDA right now\?[\s\S]*Answer briefly/);
});
